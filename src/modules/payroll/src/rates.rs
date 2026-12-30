//! The rates a payroll uses (spec 130, decisions 2 and 8): one row a rate
//! and the days it is in force; two rows of one rate never overlap; nothing
//! works out on a row the workspace's owner has not accepted. The product
//! offers a file of a year's rates, each row with its source; loading it
//! writes rows nobody has accepted yet.
//!
//! The keys are names, never values: what each one is worth is a row's.

use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::wire::tidy;

use crate::model::{
    Accepting, Awaited, Differs, Loaded, Loading, NewParameter, Parameter, ParameterFilter,
    ParameterRow, Settings, SettingsChange,
};
use crate::working::{Piece, Rates};

/// Every rate a payroll reads, and how often it changes as a rule.
pub const KEYS: &[(&str, &str)] = &[
    ("min_wage_monthly", "yearly"),
    ("sgk_employee_rate", "by_law"),
    ("unemployment_employee_rate", "by_law"),
    ("sgk_employer_rate", "by_law"),
    ("unemployment_employer_rate", "by_law"),
    ("treasury_discount_rate", "by_law"),
    ("treasury_discount_manufacturing_rate", "by_law"),
    ("base_ceiling_multiple", "by_law"),
    ("tax_bracket_1_upto", "yearly"),
    ("tax_bracket_1_rate", "yearly"),
    ("tax_bracket_2_upto", "yearly"),
    ("tax_bracket_2_rate", "yearly"),
    ("tax_bracket_3_upto", "yearly"),
    ("tax_bracket_3_rate", "yearly"),
    ("tax_bracket_4_upto", "yearly"),
    ("tax_bracket_4_rate", "yearly"),
    ("tax_bracket_5_rate", "yearly"),
    ("stamp_tax_rate", "by_law"),
    ("meal_tax_exempt_daily", "yearly"),
    ("meal_sgk_exempt_daily", "yearly"),
    ("travel_tax_exempt_daily", "yearly"),
    ("disability_1_monthly", "yearly"),
    ("disability_2_monthly", "yearly"),
    ("disability_3_monthly", "yearly"),
    ("severance_ceiling", "half_yearly"),
];

/// What every day of a run's month must have a row of.
pub const NEEDED: &[&str] = &[
    "min_wage_monthly",
    "sgk_employee_rate",
    "unemployment_employee_rate",
    "sgk_employer_rate",
    "unemployment_employer_rate",
    "base_ceiling_multiple",
    "tax_bracket_1_upto",
    "tax_bracket_1_rate",
    "tax_bracket_2_upto",
    "tax_bracket_2_rate",
    "tax_bracket_3_upto",
    "tax_bracket_3_rate",
    "tax_bracket_4_upto",
    "tax_bracket_4_rate",
    "tax_bracket_5_rate",
    "stamp_tax_rate",
];

/// The files the product offers, by name.
pub const FILES: &[(&str, &str)] = &[
    ("tr-2026", include_str!("../rates/tr-2026.toml")),
    ("tr-2027", include_str!("../rates/tr-2027.toml")),
];

const FIELDS: &str = "record::id(id) AS id, key, value, first_day, last_day, kind, source, secondary, \
     file, note, accepted_by.email AS accepted_by_email, accepted_at";

const STALE: &str = "{\"code\":\"payroll.stale\",\"field\":\"version\"}";

pub fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("payroll.bad_day").on_field(field))
}

pub fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// A row as it is shown: whether it is accepted, and what the product's file
/// says instead where it says another value for some of its days.
fn shown(row: ParameterRow, files: &[File], closed: Option<&str>, owner: bool) -> Parameter {
    let accepted = row.accepted_by_email.is_some();
    let (other, days) = match other_in_a_file(&row, files, closed) {
        Some((other, days)) => (Some(other), days),
        None => (None, None),
    };
    Parameter {
        may_take: days.is_some() && (owner || !accepted),
        file_differs: other.is_some(),
        file_value: other.as_ref().map(|file| file.value),
        file_source: other.as_ref().map(|file| file.source.clone()),
        file_note: other.and_then(|file| file.note),
        accepted,
        row,
    }
}

/// Whether two stretches of days share one; no last day is no end.
fn meet(first: &str, last: Option<&str>, other_first: &str, other_last: Option<&str>) -> bool {
    last.is_none_or(|last| other_first <= last) && other_last.is_none_or(|last| first <= last)
}

/// The first and last day a file's value may take of a row.
type Days = (NaiveDate, Option<NaiveDate>);

/// What the product's files say instead of a row, where they give its rate
/// another value on some of its days, and the days that value may take: the
/// first with a day left to take, or the first of all when none has one.
fn other_in_a_file(
    row: &ParameterRow,
    files: &[File],
    closed: Option<&str>,
) -> Option<(FileValue, Option<Days>)> {
    let mut others = files.iter().flat_map(|file| {
        file.rows
            .iter()
            .filter(|one| {
                one.key == row.key
                    && meet(
                        &one.first_day,
                        one.last_day.as_deref(),
                        &row.first_day,
                        row.last_day.as_deref(),
                    )
            })
            .filter_map(move |one| {
                let value = Decimal::from_str_exact(one.value.trim()).ok()?;
                let other = (value != row.value).then(|| FileValue {
                    tag: file.tag(),
                    value,
                    first_day: one.first_day.clone(),
                    last_day: one.last_day.clone(),
                    kind: one.kind.clone(),
                    source: one.source.clone(),
                    secondary: one.secondary,
                    note: one.note.clone(),
                })?;
                let days = days_to_take(row, &other, closed);
                Some((other, days))
            })
    });
    let first = others.next()?;
    if first.1.is_some() {
        return Some(first);
    }
    Some(others.find(|(_, days)| days.is_some()).unwrap_or(first))
}

/// The days of a row its file's value may take: those both have, after the
/// last closed month. None when every one of them is in a closed month.
fn days_to_take(row: &ParameterRow, file: &FileValue, closed: Option<&str>) -> Option<Days> {
    let day = |text: &str| a_day(text, "firstDay").ok();
    let mut first = day(&row.first_day)?.max(day(&file.first_day)?);
    if let Some(month) = closed {
        let (_, end) = crate::runs::month_days(month).ok()?;
        first = first.max(end.succ_opt()?);
    }
    let last = match (row.last_day.as_deref(), file.last_day.as_deref()) {
        (Some(one), Some(other)) => Some(day(one)?.min(day(other)?)),
        (Some(one), None) | (None, Some(one)) => Some(day(one)?),
        (None, None) => None,
    };
    last.is_none_or(|last| first <= last)
        .then_some((first, last))
}

/// The last month any company closed, if one is: a rate is a shared list, and
/// a closed month's rates stay.
async fn last_closed_month(handle: &Handle) -> Result<Option<String>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE month FROM payroll_run WHERE state = 'closed'
                 ORDER BY month DESC LIMIT 1",
        )
        .await
        .map_err(AppError::from)?;
    let months: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(months.into_iter().next())
}

fn every_file() -> Result<Vec<File>> {
    FILES.iter().map(|(name, _)| file_of(name)).collect()
}

/// Every row in force on some day between two days, both counted.
pub async fn rows_between(
    handle: &Handle,
    from: NaiveDate,
    until: NaiveDate,
) -> Result<Vec<ParameterRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM payroll_parameter
                 WHERE first_day <= $until AND (last_day = NONE OR last_day >= $from)
                 ORDER BY key, first_day"
        ))
        .bind(("from", day_text(from)))
        .bind(("until", day_text(until)))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The rows, a year's (this year's unless said), of one rate or all.
pub async fn list(ctx: &Ctx, filter: ParameterFilter) -> Result<Vec<Parameter>> {
    let year: i32 = match tidy(filter.year) {
        Some(year) => year
            .parse()
            .map_err(|_| AppError::new("payroll.bad_year").on_field("year"))?,
        None => ctx.today().date.year(),
    };
    let from = NaiveDate::from_ymd_opt(year, 1, 1)
        .ok_or_else(|| AppError::new("payroll.bad_year").on_field("year"))?;
    let until = NaiveDate::from_ymd_opt(year, 12, 31)
        .ok_or_else(|| AppError::new("payroll.bad_year").on_field("year"))?;
    let key = tidy(filter.key);
    let show = tidy(filter.show).unwrap_or_else(|| "all".into());
    let files = every_file()?;
    let closed = last_closed_month(ctx.handle()).await?;
    let owner = ctx.role() == Role::Owner;
    Ok(rows_between(ctx.handle(), from, until)
        .await?
        .into_iter()
        .filter(|row| key.as_ref().is_none_or(|key| row.key == *key))
        .map(|row| shown(row, &files, closed.as_deref(), owner))
        .filter(|row| match show.as_str() {
            "waiting" => !row.accepted,
            "accepted" => row.accepted,
            "differs" => row.file_differs,
            _ => true,
        })
        .collect())
}

/// A row typed by the owner or a payroll manager, not yet accepted.
pub async fn create(ctx: &Ctx, input: NewParameter) -> Result<Parameter> {
    let key = input.key.trim().to_string();
    let kind = match KEYS.iter().find(|(one, _)| *one == key) {
        Some((_, kind)) => tidy(input.kind).unwrap_or_else(|| (*kind).into()),
        None => {
            return Err(AppError::new("payroll.no_such_rate")
                .on_field("key")
                .with("key", key));
        }
    };
    if !["yearly", "half_yearly", "by_law"].contains(&kind.as_str()) {
        return Err(AppError::new("payroll.no_such_kind").on_field("kind"));
    }
    if input.value.is_sign_negative() {
        return Err(AppError::new("payroll.bad_value").on_field("value"));
    }
    let first = a_day(&input.first_day, "firstDay")?;
    let last = tidy(input.last_day)
        .map(|day| a_day(&day, "lastDay"))
        .transpose()?;
    if last.is_some_and(|last| last < first) {
        return Err(AppError::new("payroll.ends_before_it_begins").on_field("lastDay"));
    }
    let id = write(
        ctx.handle(),
        &key,
        input.value,
        first,
        last,
        &kind,
        tidy(input.source),
        false,
        None,
        tidy(input.note),
    )
    .await?;
    get(ctx, &id).await
}

const DISCOUNT_KEYS: &[&str] = &[
    "treasury_discount_rate",
    "treasury_discount_manufacturing_rate",
];

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredRate {
    rate: Decimal,
}

/// A discount larger than the employer share on any overlapping day is
/// refused, and so is an employer share smaller than a discount already
/// stored for those days. The two are the same rate on the same base.
async fn discount_fits(
    handle: &Handle,
    key: &str,
    value: Decimal,
    first: NaiveDate,
    last: Option<NaiveDate>,
) -> Result<()> {
    let (discount, others): (bool, &[&str]) = if DISCOUNT_KEYS.contains(&key) {
        (true, &["sgk_employer_rate"])
    } else if key == "sgk_employer_rate" {
        (false, DISCOUNT_KEYS)
    } else {
        return Ok(());
    };
    let mut found = handle
        .conn()
        .query(
            "SELECT type::decimal(value) AS rate FROM payroll_parameter WHERE key IN $keys
                 AND first_day <= ($last ?? '9999-12-31')
                 AND (last_day = NONE OR last_day >= $first)",
        )
        .bind((
            "keys",
            others
                .iter()
                .map(|key| (*key).to_string())
                .collect::<Vec<_>>(),
        ))
        .bind(("first", day_text(first)))
        .bind(("last", last.map(day_text)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StoredRate> = found.take(0).map_err(AppError::from)?;
    let larger = if discount {
        rows.iter().any(|row| value > row.rate)
    } else {
        rows.iter().any(|row| row.rate > value)
    };
    if larger {
        Err(AppError::new("payroll.bad_value").on_field("value"))
    } else {
        Ok(())
    }
}

/// One row written, if no row of the same rate is in force on any of its
/// days: two writers of one rate meet on its key's row.
#[allow(clippy::too_many_arguments)]
async fn write(
    handle: &Handle,
    key: &str,
    value: Decimal,
    first: NaiveDate,
    last: Option<NaiveDate>,
    kind: &str,
    source: Option<String>,
    secondary: bool,
    file: Option<String>,
    note: Option<String>,
) -> Result<String> {
    discount_fits(handle, key, value, first, last).await?;
    let id = xlarge_platform::ids::new_id();
    handle
        .guarded(
            "UPSERT type::record('payroll_key', $key) SET writes = (writes ?? 0) + 1;
             LET $over = (SELECT VALUE id FROM payroll_parameter WHERE key = $key
                 AND first_day <= ($last ?? '9999-12-31') AND (last_day = NONE OR last_day >= $first));
             IF array::len($over) > 0 {
                 THROW '{\"code\":\"payroll.overlaps\",\"field\":\"firstDay\"}'
             };
             CREATE type::record('payroll_parameter', $id) SET key = $key, value = <decimal> $value,
                 first_day = $first, last_day = $last ?? NONE, kind = $kind, source = $source ?? NONE,
                 secondary = $secondary, file = $file ?? NONE, note = $note ?? NONE;",
        )
        .bind("id", &id)
        .bind("key", key)
        .bind("value", value.to_string())
        .bind("first", day_text(first))
        .bind("last", last.map(day_text))
        .bind("kind", kind)
        .bind("source", source)
        .bind("secondary", secondary)
        .bind("file", file)
        .bind("note", note)
        .run()
        .await?;
    Ok(id)
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Parameter> {
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('payroll_parameter', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<ParameterRow> = found.take(0).map_err(AppError::from)?;
    let row = one.ok_or_else(|| AppError::not_found("payroll.no_such_parameter").with("id", id))?;
    let closed = last_closed_month(ctx.handle()).await?;
    Ok(shown(
        row,
        &every_file()?,
        closed.as_deref(),
        ctx.role() == Role::Owner,
    ))
}

/// A row taken back: one not accepted, or one no closed run's month used.
pub async fn delete(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let was = get(ctx, id).await?;
    if was.accepted && ctx.role() != Role::Owner {
        return Err(AppError::forbidden("payroll.owner_accepts"));
    }
    ctx.handle()
        .guarded(
            "LET $row = type::record('payroll_parameter', $id);
             LET $used = (SELECT VALUE id FROM payroll_run WHERE state = 'closed'
                 AND string::concat(month, '-31') >= $row.first_day
                 AND ($row.last_day = NONE OR string::concat(month, '-01') <= $row.last_day));
             IF array::len($used) > 0 {
                 THROW '{\"code\":\"payroll.rate_used\",\"field\":\"id\"}'
             };
             DELETE $row;",
        )
        .bind("id", &was.row.id)
        .run()
        .await?;
    Ok(serde_json::json!({ "deleted": was.row.id, "next": { "screen": "screen:payroll.rates" } }))
}

/// The value the product's file gives, taken in place of a row's, for the days
/// no closed run used: a closed month keeps the rates it was worked out on.
///
/// The row is written again for the days it keeps, as it was, accepted by whom
/// it was; the file's value is a row of its own for the rest, and waits for
/// the owner to accept it like every other. Taking an accepted row's place is
/// the owner's.
pub async fn take(ctx: &Ctx, id: &str) -> Result<Parameter> {
    let was = get(ctx, id).await?;
    if was.accepted && ctx.role() != Role::Owner {
        return Err(AppError::forbidden("payroll.owner_accepts"));
    }
    let row = was.row;
    let closed = last_closed_month(ctx.handle()).await?;
    let (file, days) = other_in_a_file(&row, &every_file()?, closed.as_deref())
        .ok_or_else(|| AppError::new("payroll.nothing_to_take").on_field("id"))?;
    let (first, last) = days.ok_or_else(|| AppError::new("payroll.rate_used").on_field("id"))?;
    let mut kept: Vec<serde_json::Value> = Vec::new();
    if let Some(day) = first.pred_opt().map(day_text)
        && row.first_day <= day
    {
        kept.push(serde_json::json!({
            "id": xlarge_platform::ids::new_id(), "first": row.first_day, "last": day,
        }));
    }
    if let Some(day) = last.and_then(|last| last.succ_opt()).map(day_text)
        && row.last_day.as_ref().is_none_or(|last| *last >= day)
    {
        kept.push(serde_json::json!({
            "id": xlarge_platform::ids::new_id(), "first": day, "last": row.last_day,
        }));
    }
    discount_fits(ctx.handle(), &row.key, file.value, first, last).await?;
    let made = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "UPSERT type::record('payroll_key', $key) SET writes = (writes ?? 0) + 1;
             LET $was = (SELECT * FROM type::record('payroll_parameter', $id))[0];
             IF $was = NONE { THROW '{\"code\":\"payroll.no_such_parameter\",\"field\":\"id\"}' };
             LET $used = (SELECT VALUE id FROM payroll_run WHERE state = 'closed'
                 AND string::concat(month, '-31') >= $first
                 AND string::concat(month, '-01') <= ($last ?? '9999-12-31'));
             IF array::len($used) > 0 {
                 THROW '{\"code\":\"payroll.rate_used\",\"field\":\"id\"}'
             };
             DELETE type::record('payroll_parameter', $id);
             FOR $part IN $kept {
                 CREATE type::record('payroll_parameter', $part.id) SET key = $was.key,
                     value = $was.value, first_day = $part.first, last_day = $part.last ?? NONE,
                     kind = $was.kind, source = $was.source, secondary = $was.secondary,
                     file = $was.file, note = $was.note,
                     accepted_by = $was.accepted_by, accepted_at = $was.accepted_at;
             };
             CREATE type::record('payroll_parameter', $made) SET key = $key,
                 value = <decimal> $value, first_day = $first, last_day = $last ?? NONE,
                 kind = $kind, source = $source, secondary = $secondary, file = $file,
                 note = $note ?? NONE;",
        )
        .bind("key", &row.key)
        .bind("id", &row.id)
        .bind("made", &made)
        .bind("kept", serde_json::Value::Array(kept))
        .bind("value", file.value.to_string())
        .bind("first", day_text(first))
        .bind("last", last.map(day_text))
        .bind("kind", file.kind)
        .bind("source", file.source)
        .bind("secondary", file.secondary)
        .bind("file", file.tag)
        .bind("note", file.note)
        .run()
        .await?;
    get(ctx, &made).await
}

/// The owner accepts every row in force on some day between two days:
/// from now on a run of those days works out on them.
pub async fn accept(ctx: &Ctx, input: Accepting) -> Result<serde_json::Value> {
    if !ctx.administers_workspace() {
        return Err(AppError::forbidden("payroll.owner_accepts"));
    }
    let from = a_day(&input.from, "from")?;
    let until = a_day(&input.until, "until")?;
    if until < from {
        return Err(AppError::new("payroll.ends_before_it_begins").on_field("until"));
    }
    let mut accepted = ctx
        .handle()
        .guarded(
            "UPDATE payroll_parameter SET accepted_by = type::record('app_user', $me), accepted_at = time::now()
                 WHERE accepted_by = NONE AND first_day <= $until AND (last_day = NONE OR last_day >= $from)
                 RETURN VALUE record::id(id);",
        )
        .bind("me", ctx.actor())
        .bind("from", day_text(from))
        .bind("until", day_text(until))
        .run()
        .await?;
    let ids: Vec<String> = accepted.take(0)?;
    Ok(
        serde_json::json!({ "accepted": ids.len(), "from": day_text(from), "until": day_text(until) }),
    )
}

#[derive(Debug, Deserialize)]
struct File {
    file: String,
    version: i64,
    rows: Vec<FileRow>,
    /// The figures of the file's days that are not published yet.
    #[serde(default)]
    awaited: Vec<FileAwaited>,
}

/// Rates nobody has published yet for these days, and who will: never a value.
#[derive(Debug, Deserialize)]
struct FileAwaited {
    rates: Vec<String>,
    first_day: String,
    last_day: String,
    note: String,
}

impl File {
    /// What a row it wrote says it came from: `tr-2026@2`.
    fn tag(&self) -> String {
        format!("{}@{}", self.file, self.version)
    }
}

/// The value a file gives a rate, with where it was read.
struct FileValue {
    tag: String,
    value: Decimal,
    first_day: String,
    last_day: Option<String>,
    kind: String,
    source: String,
    secondary: bool,
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FileRow {
    /// The rate's key; `rate` in the file.
    #[serde(rename = "rate")]
    key: String,
    value: String,
    first_day: String,
    #[serde(default)]
    last_day: Option<String>,
    kind: String,
    source: String,
    #[serde(default)]
    secondary: bool,
    #[serde(default)]
    note: Option<String>,
}

fn file_of(name: &str) -> Result<File> {
    let text = FILES
        .iter()
        .find(|(one, _)| *one == name)
        .map(|(_, text)| *text)
        .ok_or_else(|| AppError::not_found("payroll.no_such_file").on_field("file"))?;
    toml::from_str(text).map_err(|_| AppError::internal("payroll.file_unreadable"))
}

/// The last day before the first row of a rate that is there already, when
/// that row begins after `first`: the days a file's row with no end may still
/// take.
async fn days_before_another(
    handle: &Handle,
    key: &str,
    first: NaiveDate,
) -> Result<Option<NaiveDate>> {
    let begins = rows_between(handle, first, a_day("9999-12-31", "file")?)
        .await?
        .into_iter()
        .filter(|row| row.key == key)
        .map(|row| row.first_day)
        .min();
    let Some(begins) = begins else {
        return Ok(None);
    };
    Ok(a_day(&begins, "file")?
        .pred_opt()
        .filter(|before| *before >= first))
}

/// A file's rows written, none accepted: a row whose rate already has a row
/// on one of its days is left, and named; one left whose value is another is
/// named with both, to be taken or not (`take`).
pub async fn load(ctx: &Ctx, input: Loading) -> Result<Loaded> {
    let file = file_of(input.file.trim())?;
    let tag = file.tag();
    let mut written = 0;
    let mut left = Vec::new();
    for row in &file.rows {
        let value = Decimal::from_str_exact(row.value.trim())
            .map_err(|_| AppError::internal("payroll.file_unreadable"))?;
        let first = a_day(&row.first_day, "file")?;
        let last = row
            .last_day
            .as_deref()
            .map(|day| a_day(day, "file"))
            .transpose()?;
        match write(
            ctx.handle(),
            &row.key,
            value,
            first,
            last,
            &row.kind,
            Some(row.source.clone()),
            row.secondary,
            Some(tag.clone()),
            row.note.clone(),
        )
        .await
        {
            Ok(_) => written += 1,
            Err(err) if err.code == "payroll.overlaps" => {
                // A later year's file loaded first holds a rate that has no
                // end from its own first day on: the days before it are still
                // this file's to give.
                let before = match last {
                    Some(_) => None,
                    None => days_before_another(ctx.handle(), &row.key, first).await?,
                };
                match before {
                    Some(until) => {
                        write(
                            ctx.handle(),
                            &row.key,
                            value,
                            first,
                            Some(until),
                            &row.kind,
                            Some(row.source.clone()),
                            row.secondary,
                            Some(tag.clone()),
                            row.note.clone(),
                        )
                        .await?;
                        written += 1;
                    }
                    None => left.push(format!("{} {}", row.key, row.first_day)),
                }
            }
            Err(err) => return Err(err),
        }
    }
    let days: Vec<&str> = file.rows.iter().map(|row| row.first_day.as_str()).collect();
    let from = a_day(days.iter().min().copied().unwrap_or_default(), "file")?;
    let until = a_day("9999-12-31", "file")?;
    let differs = rows_between(ctx.handle(), from, until)
        .await?
        .into_iter()
        .filter_map(|row| {
            let other = other_in_a_file(&row, std::slice::from_ref(&file), None)?.0;
            Some(Differs {
                id: row.id,
                key: row.key,
                first_day: row.first_day,
                value: row.value,
                file_value: other.value,
            })
        })
        .collect();
    Ok(Loaded {
        file: tag,
        written,
        left,
        differs,
    })
}

/// The refusal of a day whose rate a file still awaits, naming the figure in
/// words: its publication is what is missing, not a row somebody forgot. None
/// when no file awaits it.
pub fn awaited_on(key: &str, day: NaiveDate) -> Option<AppError> {
    let text = day_text(day);
    let awaited = every_file().ok()?.iter().any(|file| {
        file.awaited.iter().any(|one| {
            one.rates.iter().any(|rate| rate == key)
                && one.first_day <= text
                && text <= one.last_day
        })
    });
    awaited.then(|| {
        AppError::new("payroll.rate_awaited")
            .on_field("month")
            .with("figure", format!("payroll.key.{key}"))
            .with("day", &text)
    })
}

/// The figures the product's files await and this workspace has no row of,
/// each with its days and who publishes it.
pub async fn awaited(ctx: &Ctx) -> Result<Vec<Awaited>> {
    let mut out = Vec::new();
    for file in every_file()? {
        for one in &file.awaited {
            let there = rows_between(
                ctx.handle(),
                a_day(&one.first_day, "file")?,
                a_day(&one.last_day, "file")?,
            )
            .await?;
            for key in &one.rates {
                if there.iter().all(|row| row.key != *key) {
                    out.push(Awaited {
                        key: key.clone(),
                        first_day: one.first_day.clone(),
                        last_day: one.last_day.clone(),
                        note: one.note.clone(),
                        file: file.tag(),
                    });
                }
            }
        }
    }
    Ok(out)
}

/// The row of a rate in force on a day, if there is one.
fn in_force<'a>(rows: &'a [ParameterRow], key: &str, day: &str) -> Option<&'a ParameterRow> {
    rows.iter().find(|row| {
        row.key == key
            && row.first_day.as_str() <= day
            && row.last_day.as_deref().is_none_or(|last| last >= day)
    })
}

/// The rates of one day: every rate with a row that day, each accepted.
pub fn rates_on(rows: &[ParameterRow], day: NaiveDate) -> Result<Rates> {
    let text = day_text(day);
    let mut rates = Rates::new();
    for (key, _) in KEYS {
        if let Some(row) = in_force(rows, key, &text) {
            if row.accepted_by_email.is_none() {
                return Err(AppError::new("payroll.not_accepted")
                    .on_field("month")
                    .with("key", *key)
                    .with("day", &text));
            }
            rates.insert((*key).to_string(), row.value);
        }
    }
    for key in NEEDED {
        if !rates.contains_key(*key) {
            if let Some(awaited) = awaited_on(key, day) {
                return Err(awaited);
            }
            return Err(AppError::new("payroll.rates_missing")
                .on_field("month")
                .with("key", *key)
                .with("day", &text));
        }
    }
    Ok(rates)
}

/// The days between two, cut wherever a rate changes, each piece with its
/// rates.
pub fn pieces(rows: &[ParameterRow], from: NaiveDate, until: NaiveDate) -> Result<Vec<Piece>> {
    let mut out: Vec<Piece> = Vec::new();
    let mut day = from;
    while day <= until {
        let rates = rates_on(rows, day)?;
        match out.last_mut() {
            Some(piece) if piece.rates == rates => piece.until = day,
            _ => out.push(Piece {
                from: day,
                until: day,
                rates,
            }),
        }
        day = day
            .succ_opt()
            .ok_or_else(|| AppError::internal("payroll.no_next_day"))?;
    }
    Ok(out)
}

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let mut found = handle
        .conn()
        .query("SELECT 'the' AS id, treasury_discount, manufacturing, version FROM type::record('payroll_settings', 'the')")
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or(Settings {
        id: "the".into(),
        treasury_discount: false,
        manufacturing: false,
        version: 0,
    }))
}

/// Whether the workspace takes the treasury's discount, at the manufacturing
/// rate or not: the owner's.
pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    if !ctx.administers_workspace() {
        return Err(AppError::forbidden("payroll.owner_sets_this"));
    }
    let guarded = if change.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('payroll_settings', 'the')) {{ THROW '{STALE}' }};
             CREATE type::record('payroll_settings', 'the') SET
                 treasury_discount = $discount ?? false, manufacturing = $manufacturing ?? false;"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('payroll_settings', 'the') SET
                 treasury_discount = $discount ?? treasury_discount,
                 manufacturing = $manufacturing ?? manufacturing, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("discount", change.treasury_discount)
        .bind("manufacturing", change.manufacturing)
        .bind("version", change.version)
        .run()
        .await?;
    settings(ctx.handle()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finished year awaits nothing.
    #[test]
    fn the_2026_file_is_whole() {
        assert!(file_of("tr-2026").expect("a file").awaited.is_empty());
    }

    #[test]
    fn every_file_s_row_is_a_rate_this_module_reads_and_names_its_source() {
        for (name, _) in FILES {
            let file = file_of(name).expect("a file");
            assert!(!file.rows.is_empty());
            for row in &file.rows {
                assert!(
                    KEYS.iter().any(|(key, _)| *key == row.key),
                    "{name}: {}",
                    row.key
                );
                assert!(
                    row.source.starts_with("https://"),
                    "{name}: {} names no source",
                    row.key
                );
                assert!(
                    Decimal::from_str_exact(&row.value).is_ok(),
                    "{name}: {}",
                    row.key
                );
            }
            // A rate every month needs is a row or is awaited by name, never
            // both and never neither: a file with a hole says which.
            for key in NEEDED {
                let row = file.rows.iter().any(|row| row.key == *key);
                let awaited = file
                    .awaited
                    .iter()
                    .any(|one| one.rates.iter().any(|rate| rate == key));
                assert!(row != awaited, "{name}: {key} row {row}, awaited {awaited}");
            }
            for one in &file.awaited {
                assert!(!one.note.is_empty() && one.first_day <= one.last_day);
                for key in &one.rates {
                    assert!(KEYS.iter().any(|(known, _)| known == key), "{name}: {key}");
                }
            }
        }
    }
}
