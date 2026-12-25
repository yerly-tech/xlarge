//! Catering (spec 129): what was served a day, by a supplier where named,
//! for how many heads and at what cost each; a month's heads and cost worked
//! out when read, never kept.

use rust_decimal::Decimal;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::wire::tidy;

use crate::cafeteria::a_day;
use crate::model::{Catered, CateringChange, CateringRow, Month, MonthFilter, NewCatering};

const FIELDS: &str =
    "record::id(id) AS id, day, what, supplier, headcount, unit_cost, note, version";

const STALE: &str = "{\"code\":\"workplace.stale\",\"field\":\"version\"}";

/// The most catering one month reads.
const MOST: usize = 2000;

async fn supplier_name(ctx: &Ctx, supplier: Option<&str>) -> Result<Option<String>> {
    Ok(match supplier {
        Some(id) if ctx.workspace_has("partners") => {
            xlarge_module_partners::published::by_id(ctx.handle(), id)
                .await?
                .map(|partner| partner.name)
        }
        _ => None,
    })
}

/// How many places a catering's cost is worked out at: the workspace's own
/// currency's.
async fn places(ctx: &Ctx) -> Result<u32> {
    xlarge_platform::money::base_places(ctx, xlarge_module_currency::published::places_of).await
}

async fn shown(ctx: &Ctx, row: CateringRow, places: u32) -> Result<Catered> {
    Ok(Catered {
        supplier_name: supplier_name(ctx, row.supplier.as_deref()).await?,
        cost: Rounding::HalfUp.apply(Decimal::from(row.headcount) * row.unit_cost, places),
        row,
    })
}

async fn row(handle: &Handle, id: &str) -> Result<CateringRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('catering', $id) WHERE {}",
            company::READ_IN
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<CateringRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("workplace.no_such_catering").with("id", id))
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Catered> {
    let row = row(ctx.handle(), id).await?;
    shown(ctx, row, places(ctx).await?).await
}

fn a_month(text: &str) -> Result<String> {
    let text = text.trim();
    chrono::NaiveDate::parse_from_str(&format!("{text}-01"), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m").to_string())
        .map_err(|_| AppError::new("workplace.bad_month").on_field("month"))
}

/// One month's catering, the latest day first, with its heads and cost.
pub async fn month(ctx: &Ctx, filter: MonthFilter) -> Result<Month> {
    let month = match tidy(filter.month) {
        Some(month) => a_month(&month)?,
        None => ctx.today().date.format("%Y-%m").to_string(),
    };
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM catering WHERE string::starts_with(day, $month) {}
                 ORDER BY day DESC, what LIMIT {MOST}",
            company::READ_AND
        ))
        .bind(("month", format!("{month}-")))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<CateringRow> = found.take(0).map_err(AppError::from)?;
    let places = places(ctx).await?;
    let mut served = Vec::with_capacity(rows.len());
    for row in rows {
        served.push(shown(ctx, row, places).await?);
    }
    let heads = served.iter().map(|one| one.row.headcount).sum();
    let cost = served.iter().map(|one| one.cost).sum();
    Ok(Month {
        month,
        heads,
        cost,
        currency: xlarge_platform::tenant::get_by_handle(ctx)
            .await?
            .base_currency,
        served,
    })
}

fn checked_what(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 {
        return Err(AppError::new("workplace.say_what").on_field("what"));
    }
    Ok(text.to_string())
}

fn checked_heads(headcount: i64) -> Result<i64> {
    if !(0..=100_000).contains(&headcount) {
        return Err(AppError::new("workplace.bad_headcount").on_field("headcount"));
    }
    Ok(headcount)
}

fn checked_cost(cost: Option<Decimal>) -> Result<Decimal> {
    let cost = cost.unwrap_or_default();
    if cost.is_sign_negative() {
        return Err(AppError::new("workplace.bad_cost").on_field("unitCost"));
    }
    Ok(cost)
}

/// A catering note stops at 1000 characters. Past that the schema would answer
/// `db.invalid_value`; the person is told `workplace.too_long` instead.
fn a_note(text: Option<String>) -> Result<Option<String>> {
    match tidy(text) {
        Some(text) if text.chars().count() > 1000 => {
            Err(AppError::new("workplace.too_long").on_field("note"))
        }
        other => Ok(other),
    }
}

/// What was served a day: no fewer than no heads, no cost below nothing.
pub async fn create(ctx: &Ctx, input: NewCatering) -> Result<Catered> {
    let day = a_day(&input.day, "day")?.format("%Y-%m-%d").to_string();
    let what = checked_what(&input.what)?;
    let headcount = checked_heads(input.headcount)?;
    let cost = checked_cost(input.unit_cost)?;
    let supplier = match tidy(input.supplier) {
        Some(id) => {
            if supplier_name(ctx, Some(&id)).await?.is_none() {
                return Err(AppError::not_found("workplace.no_such_supplier").on_field("supplier"));
            }
            Some(id.trim_start_matches("partner:").to_string())
        }
        None => None,
    };
    let id = xlarge_platform::ids::new_id();
    let company = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(
            "CREATE type::record('catering', $id) SET
                 company = type::record('company', $company), day = $day, what = $what,
                 supplier = $supplier ?? NONE, headcount = $headcount, unit_cost = <decimal> $cost,
                 note = $note ?? NONE, created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("company", company)
        .bind("day", day)
        .bind("what", what)
        .bind("supplier", supplier)
        .bind("headcount", headcount)
        .bind("cost", cost.to_string())
        .bind("note", a_note(input.note)?)
        .bind("me", ctx.actor())
        .run()
        .await?;
    get(ctx, &id).await
}

/// What was served, how many and the cost, at the version read.
pub async fn update(ctx: &Ctx, change: CateringChange) -> Result<Catered> {
    let was = row(ctx.handle(), &change.id).await?;
    let what = change.what.as_deref().map(checked_what).transpose()?;
    let headcount = change.headcount.map(checked_heads).transpose()?;
    let cost = change
        .unit_cost
        .map(|cost| checked_cost(Some(cost)))
        .transpose()?;
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('catering', $id) SET what = $what ?? what,
                 headcount = $headcount ?? headcount,
                 unit_cost = IF $cost != NONE THEN <decimal> $cost ELSE unit_cost END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("what", what)
        .bind("headcount", headcount)
        .bind("cost", cost.map(|cost| cost.to_string()))
        .bind("set_note", change.note.is_some())
        .bind("note", a_note(change.note)?)
        .run()
        .await?;
    get(ctx, &was.id).await
}

/// One taken back, written by mistake, at the version read.
pub async fn delete(ctx: &Ctx, id: &str, version: i64) -> Result<serde_json::Value> {
    let was = row(ctx.handle(), id).await?;
    ctx.handle()
        .guarded(format!(
            "LET $gone = (DELETE type::record('catering', $id) WHERE version = $version RETURN BEFORE);
             IF array::len($gone) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", version)
        .run()
        .await?;
    Ok(serde_json::json!({ "deleted": was.id, "next": { "screen": "screen:workplace.catering" } }))
}
