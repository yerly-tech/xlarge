//! A line spread over months (spec 196).
//!
//! The schedule is kept. Each month that has arrived is one posted entry,
//! and that slice is kept so the month is not posted twice. Revenue moves
//! account 380 into the income account; an expense moves the expense account
//! out of 180. Earlier months take an equal share, rounded down to whole minor
//! units, and the last month takes what is left, so the months add up to the line.

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy::ToZero;
use serde::Deserialize;
use serde::Serialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::DEFAULT_COMPANY;
use xlarge_platform::ids;

use crate::ledger::{self, Draft, DraftLine};
use crate::model::Account;

const MONTHS_AT_MOST: i64 = 60;
const REVENUE_HELD: &str = "380";
const EXPENSE_HELD: &str = "180";

/// One schedule, as the screen lists it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Deferral {
    pub id: String,
    /// `revenue` or `expense`.
    pub kind: String,
    /// The income or expense account, by its code.
    pub account: String,
    pub amount: Decimal,
    /// `2026-01`, the first month.
    pub start: String,
    pub months: i64,
    pub description: String,
}

/// What the form sends. `months` arrives as text from a box and as a number
/// from a call.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewDeferral {
    pub kind: String,
    pub account: String,
    pub amount: Decimal,
    pub start: String,
    #[serde(deserialize_with = "months_of")]
    pub months: i64,
    pub description: String,
}

/// Recognize every slice whose month has arrived by this day.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecognizeAsk {
    pub day: String,
}

/// How many slices this run posted. `day` is the day the form sent.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recognized {
    pub day: String,
    pub posted: i64,
    pub waiting: Vec<Waiting>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Waiting {
    pub id: String,
    pub description: String,
    pub period: String,
    pub reason: String,
    pub message: String,
}

fn months_of<'de, D>(deserializer: D) -> std::result::Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Number(number) => number
            .as_i64()
            .ok_or_else(|| serde::de::Error::custom("months")),
        serde_json::Value::String(text) => text.trim().parse().map_err(serde::de::Error::custom),
        _ => Err(serde::de::Error::custom("months")),
    }
}

fn a_month(text: &str, field: &str) -> Result<String> {
    let month = text.trim();
    let valid = month.len() == 7
        && chrono::NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").is_ok();
    if valid {
        Ok(month.to_string())
    } else {
        Err(AppError::new("accounting.bad_period").on_field(field))
    }
}

fn month_at(start: &str, index: i64) -> Result<String> {
    let year: i32 = start[..4]
        .parse()
        .map_err(|_| AppError::new("accounting.bad_period").on_field("start"))?;
    let month: i32 = start[5..7]
        .parse()
        .map_err(|_| AppError::new("accounting.bad_period").on_field("start"))?;
    let zero = year * 12 + (month - 1) + i32::try_from(index).unwrap_or(i32::MAX);
    let year = zero.div_euclid(12);
    let month = zero.rem_euclid(12) + 1;
    Ok(format!("{year:04}-{month:02}"))
}

/// The last month takes the remainder, so a single month needs no rounding.
fn monthly_share(amount: Decimal, months: i64, places: u32) -> Decimal {
    if months == 1 {
        return amount;
    }
    (amount / Decimal::from(months)).round_dp_with_strategy(places, ToZero)
}

/// Older builds split at two places. A prior base such as KWD may need even
/// smaller units before a saved schedule can post a positive share.
fn stored_share(schedule: &Schedule, places: u32) -> Decimal {
    let mut share = monthly_share(schedule.amount, schedule.months, places);
    let mut precision = places.max(2);
    while share.is_zero() && precision <= Decimal::MAX_SCALE {
        share = monthly_share(schedule.amount, schedule.months, precision);
        precision += 1;
    }
    share
}

async fn account_of(handle: &Handle, code: &str) -> Result<Account> {
    let code = code.trim();
    if code.is_empty() {
        return Err(AppError::new("field.required").on_field("account"));
    }
    let found = ledger::by_code(handle, code).await?.ok_or_else(|| {
        AppError::not_found("accounting.no_such_account")
            .with("code", code.to_string())
            .on_field("account")
    })?;
    if found.archived {
        return Err(AppError::new("accounting.account_archived")
            .with("code", found.code)
            .on_field("account"));
    }
    Ok(found)
}

/// A schedule as stored, including the company recognition must post.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Schedule {
    id: String,
    kind: String,
    account: String,
    amount: Decimal,
    start: String,
    months: i64,
    description: String,
    /// None is a row written before the field. Recognition treats that as
    /// `company:the`, not as the company the request is working in.
    #[serde(default)]
    company: Option<String>,
}

/// The schedules this request may see, earliest first.
async fn schedules(handle: &Handle) -> Result<Vec<Schedule>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, kind, account, amount, start, months, description,
                    IF company = NONE THEN NONE ELSE record::id(company) END AS company
             FROM deferral WHERE {READ_IN} ORDER BY start, id"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The schedules, earliest first.
pub async fn list(handle: &Handle) -> Result<Vec<Deferral>> {
    Ok(schedules(handle)
        .await?
        .into_iter()
        .map(|row| Deferral {
            id: row.id,
            kind: row.kind,
            account: row.account,
            amount: row.amount,
            start: row.start,
            months: row.months,
            description: row.description,
        })
        .collect())
}

/// Record a line to spread. Nothing is posted until a month has arrived.
pub async fn add(ctx: &Ctx, input: NewDeferral) -> Result<Deferral> {
    let handle = ctx.handle();
    let kind = input.kind.trim();
    let expected = match kind {
        "revenue" => "income",
        "expense" => "expense",
        _ => {
            return Err(AppError::new("accounting.bad_deferral_kind").on_field("kind"));
        }
    };
    let account = account_of(handle, &input.account).await?;
    if account.kind != expected {
        return Err(AppError::new("accounting.deferral_account").on_field("account"));
    }
    let places = crate::intake::places(ctx).await?;
    if input.amount <= Decimal::ZERO || input.amount.normalize().scale() > places {
        return Err(AppError::new("accounting.deferral_amount").on_field("amount"));
    }
    if !(1..=MONTHS_AT_MOST).contains(&input.months) {
        return Err(AppError::new("accounting.bad_months").on_field("months"));
    }
    if monthly_share(input.amount, input.months, places).is_zero() {
        return Err(AppError::new("accounting.deferral_too_small").on_field("amount"));
    }
    let start = a_month(&input.start, "start")?;
    let description = ledger::tidy(Some(input.description))
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let company = company::write_company(handle, None)?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('deferral', $id) SET
                 kind = $kind, account = $account, amount = <decimal> $amount,
                 start = $start, months = <int> $months, description = $description,
                 company = type::record('company', $company),
                 created_by = $by;",
        )
        .bind("id", id.clone())
        .bind("kind", kind.to_string())
        .bind("account", account.code.clone())
        .bind("amount", input.amount.to_string())
        .bind("start", start.clone())
        .bind("months", input.months)
        .bind("description", description.clone())
        .bind("company", company)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    Ok(Deferral {
        id,
        kind: kind.to_string(),
        account: account.code,
        amount: input.amount,
        start,
        months: input.months,
        description,
    })
}

/// The entry already written for this posting key, when a retry meets the
/// unique index instead of writing another one.
async fn entry_for_posting(handle: &Handle, posting: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE posting = $posting AND (ledger ?? 'VUK') = 'VUK' AND {READ_IN} ORDER BY id LIMIT 1"
        ))
        .bind(("posting", posting.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

#[derive(Deserialize, SurrealValue)]
struct Slice {
    period: String,
    amount: Decimal,
}

async fn posted_slices(handle: &Handle, deferral: &str) -> Result<Vec<Slice>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT period, amount FROM deferral_slice
             WHERE deferral = type::record('deferral', $deferral) ORDER BY period",
        )
        .bind(("deferral", deferral.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Post every slice whose month is the asked day or earlier, and not posted yet.
pub async fn recognize(ctx: &Ctx, input: RecognizeAsk) -> Result<Recognized> {
    let day = ledger::a_day(input.day.trim(), "day")?;
    let through = day[..7].to_string();
    let handle = ctx.handle();
    let schedules = schedules(handle).await?;
    let places = crate::intake::places(ctx).await?;
    let mut posted = 0_i64;
    let mut waiting = Vec::new();
    for schedule in schedules {
        if schedule.start > through {
            continue;
        }
        let slices = posted_slices(handle, &schedule.id).await?;
        // The first posted slice fixes the share across changes of base.
        let mut first = slices.first().map(|slice| slice.amount);
        for index in 0..schedule.months {
            let period = month_at(&schedule.start, index)?;
            if period > through {
                break;
            }
            if slices.iter().any(|slice| slice.period == period) {
                continue;
            }
            let share = *first.get_or_insert_with(|| stored_share(&schedule, places));
            let part = if index + 1 == schedule.months {
                schedule.amount - share * Decimal::from(index)
            } else {
                share
            };
            match post_slice(ctx, &schedule, &period, part).await {
                Ok(made) => posted += i64::from(made),
                Err(err) => {
                    let params: Vec<_> = err
                        .params
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();
                    let message = xlarge_platform::i18n::say_from(
                        crate::dictionary,
                        ctx.language(),
                        &err.code,
                        &params,
                    );
                    waiting.push(Waiting {
                        id: schedule.id.clone(),
                        description: schedule.description.clone(),
                        period,
                        reason: err.code,
                        message,
                    });
                    break;
                }
            }
        }
    }
    Ok(Recognized {
        day,
        posted,
        waiting,
    })
}

// A refused month holds its own schedule, including the final rounding remainder.
async fn post_slice(ctx: &Ctx, schedule: &Schedule, period: &str, part: Decimal) -> Result<bool> {
    let handle = ctx.handle();
    let (debit_code, credit_code) = if schedule.kind == "revenue" {
        (REVENUE_HELD, schedule.account.as_str())
    } else {
        (schedule.account.as_str(), EXPENSE_HELD)
    };
    let debit = account_of(handle, debit_code).await?;
    let credit = account_of(handle, credit_code).await?;
    let posting = format!("deferral:{}:{period}", schedule.id);
    // The entry belongs to the schedule's company. A row from before
    // the field is `company:the`, not whichever company is current.
    let company = schedule
        .company
        .clone()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| DEFAULT_COMPANY.to_string());
    let written = ledger::write(
        handle,
        &ctx.principal().user,
        Draft {
            year_end: None,
            day: format!("{period}-01"),
            description: format!("{} {period}", schedule.description),
            source: "manual",
            posting: Some(posting.clone()),
            reverses: None,
            document: Some(posting.clone()),
            journal: "general".into(),
            company: Some(company),
            lines: vec![
                DraftLine {
                    account: debit.id,
                    partner: None,
                    debit: part,
                    credit: Decimal::ZERO,
                    note: None,
                    analytic: Vec::new(),
                },
                DraftLine {
                    account: credit.id,
                    partner: None,
                    debit: Decimal::ZERO,
                    credit: part,
                    note: None,
                    analytic: Vec::new(),
                },
            ],
        },
    )
    .await;
    let entry = match written {
        Ok(id) => id,
        Err(err) if err.code == "db.duplicate" => {
            entry_for_posting(handle, &posting).await?.ok_or(err)?
        }
        Err(err) => return Err(err),
    };
    let slice = ids::new_id();
    match handle
        .guarded(
            "CREATE type::record('deferral_slice', $id) SET
                         deferral = type::record('deferral', $deferral),
                         period = $period, amount = <decimal> $amount,
                         entry = type::record('journal_entry', $entry);",
        )
        .bind("id", slice)
        .bind("deferral", schedule.id.clone())
        .bind("period", period)
        .bind("amount", part.to_string())
        .bind("entry", entry)
        .run()
        .await
    {
        Ok(_) => Ok(true),
        Err(err) if err.code == "db.duplicate" => Ok(false),
        Err(err) => Err(err),
    }
}
