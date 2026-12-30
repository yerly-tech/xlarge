//! What a caller may do with the currencies and their rates.

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{At, ById, Filter, Rate, RatesOf, Record, SettingRate};

const FIELDS: &str =
    "record::id(id) AS id, code, name, places, in_use, code = $base AS base, version";

const RATE_FIELDS: &str = "record::id(id) AS id, currency.code AS currency, day, rate, source, \
     fn::who(entered_by) AS entered_by";

/// The most places a rate is typed to: as the Central Bank publishes it and an
/// invoice keeps it (docs/invariants.md 403).
pub const RATE_PLACES: u32 = 6;

/// The currency the workspace keeps its books in, from the workspace's own
/// record.
pub async fn base_of(ctx: &Ctx) -> Result<String> {
    Ok(xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency)
}

/// One currency by id, `base` said against the workspace's own.
pub async fn get(handle: &Handle, id: &str, base: &str) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('currency', $id)"
        ))
        .bind(("id", id.to_string()))
        .bind(("base", base.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("currency.not_found"))
}

/// A page of currencies, by code: the ones a document may be written in — the
/// workspace's own and those switched on — unless asked for every one.
pub async fn list(
    handle: &Handle,
    page: Page,
    filter: Filter,
    base: &str,
) -> Result<Listing<Record>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    binds.push(("base", serde_json::Value::String(base.to_string())));
    if filter.show.as_deref() != Some("all") {
        conditions.push("(in_use = true OR code = $base)");
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "currency",
            fields: FIELDS,
            order_by: "code",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Record| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

/// Offer a currency for a document, or stop offering it. The workspace's own
/// is always offered: switching it off is refused.
pub async fn set_in_use(handle: &Handle, at: At, in_use: bool, base: &str) -> Result<Record> {
    let before = get(handle, &at.id, base).await?;
    if !in_use && before.base {
        return Err(AppError::new("currency.base_stays_in_use")
            .with("currency", before.code)
            .on_field("in_use"));
    }
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('currency', $id)
             SET in_use = $in_use, version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", at.id.clone()))
        .bind(("version", at.version))
        .bind(("in_use", in_use))
        .bind(("base", base.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| {
        AppError::conflict("currency.stale")
            .with("id", at.id)
            .on_field("version")
    })
}

/// A day as the workspace writes it, `2026-09-30`, or the refusal that names
/// the field.
fn day_of(given: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(given.trim(), "%Y-%m-%d")
        .map(|date| date.to_string())
        .map_err(|_| AppError::new("currency.day_invalid").on_field("day"))
}

/// Type a day's rate for a currency. A second rate for the same day and
/// currency replaces the first (docs/invariants.md 458). Refused for the
/// workspace's own currency, which is worth one of itself, and for one not
/// offered for documents.
pub async fn set_rate(
    handle: &Handle,
    input: SettingRate,
    base: &str,
    today: &str,
    who: &str,
) -> Result<Rate> {
    let currency = match (&input.id, &input.currency) {
        (Some(id), _) => get(handle, id, base).await.ok(),
        (None, Some(code)) => match crate::published::by_code(handle, code).await? {
            Some(found) => get(handle, &found.id, base).await.ok(),
            None => None,
        },
        (None, None) => None,
    }
    .ok_or_else(|| AppError::not_found("currency.not_found").on_field("currency"))?;
    if currency.base {
        return Err(AppError::new("currency.no_rate_for_base")
            .with("currency", &currency.code)
            .on_field("currency"));
    }
    if !currency.in_use {
        return Err(AppError::new("currency.not_in_use")
            .with("currency", &currency.code)
            .on_field("currency"));
    }
    if input.rate <= Decimal::ZERO {
        return Err(AppError::new("currency.rate_not_positive").on_field("rate"));
    }
    let rate = input.rate.normalize();
    if rate.scale() > RATE_PLACES {
        return Err(AppError::new("currency.rate_too_precise")
            .with("places", RATE_PLACES)
            .on_field("rate"));
    }
    let day = match input.day.as_deref().filter(|day| !day.trim().is_empty()) {
        Some(day) => day_of(day)?,
        None => today.to_string(),
    };
    let mut response = handle
        .conn()
        .query(format!(
            "UPSERT type::record('exchange_rate', $key)
             SET currency = type::record('currency', $currency), day = $day, rate = $rate,
                 source = 'manual', selling = NONE, entered_by = $who
             RETURN {RATE_FIELDS}"
        ))
        .bind(("key", format!("{}_{day}", currency.code)))
        .bind(("currency", currency.id.clone()))
        .bind(("day", day))
        .bind(("rate", rate))
        .bind(("who", who.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Rate> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("currency.rate_not_written"))
}

/// A page of rates, the newest day first: one currency's, or every one's.
pub async fn rates(handle: &Handle, page: Page, of: RatesOf) -> Result<Listing<Rate>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(id) = of.id.filter(|id| !id.trim().is_empty()) {
        conditions.push("currency = type::record('currency', $currency)");
        binds.push(("currency", serde_json::Value::String(id)));
    }
    if page.searched().is_some() {
        conditions
            .push("(currency.code CONTAINS string::uppercase($query) OR day CONTAINS $query)");
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "exchange_rate",
            fields: RATE_FIELDS,
            order_by: "day",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Rate| Cursor::at(row.day.clone(), row.id.clone()),
    )
    .await
}

/// Every currency in ISO 4217, the lira, the dollar, the euro and the pound
/// switched on. Safe to run again: a code already here is left as it is, so a
/// currency somebody switched off stays off, and a code the list gained is
/// added.
pub async fn seed(handle: &Handle) -> Result<usize> {
    const SWITCHED_ON: [&str; 4] = ["TRY", "USD", "EUR", "GBP"];
    let mut response = handle
        .conn()
        .query("SELECT VALUE code FROM currency")
        .await
        .map_err(AppError::from)?;
    let here: Vec<String> = response.take(0).map_err(AppError::from)?;
    let missing: Vec<serde_json::Value> = crate::iso::all()
        .iter()
        .filter(|currency| !here.iter().any(|code| code == currency.code))
        .map(|currency| {
            serde_json::json!({
                "code": currency.code,
                "name": currency.name,
                "places": currency.places,
                "in_use": SWITCHED_ON.contains(&currency.code),
            })
        })
        .collect();
    if missing.is_empty() {
        return Ok(0);
    }
    let added = missing.len();
    handle
        .conn()
        .query("INSERT INTO currency $rows")
        .bind(("rows", missing))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(added)
}

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "currency.switch_on",
        kind: "currency",
        id: "id",
    },
    SubjectDef {
        action: "currency.switch_off",
        kind: "currency",
        id: "id",
    },
    SubjectDef {
        action: "currency.set_rate",
        kind: "exchange_rate",
        id: "id",
    },
];

fn out<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "currency.list",
            permission: "currency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of currencies: those a document may be written in, or every one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    let base = base_of(&ctx).await?;
                    out(list(ctx.handle(), page, filter, &base).await?)
                })
            },
        },
        ActionDef {
            name: "currency.get",
            permission: "currency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One currency",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    let base = base_of(&ctx).await?;
                    out(get(ctx.handle(), &at.id, &base).await?)
                })
            },
        },
        ActionDef {
            name: "currency.switch_on",
            permission: "currency.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Offer a currency for quotes and invoices",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    let base = base_of(&ctx).await?;
                    ctx.remember(&get(ctx.handle(), &at.id, &base).await?);
                    out(set_in_use(ctx.handle(), at, true, &base).await?)
                })
            },
        },
        ActionDef {
            name: "currency.switch_off",
            permission: "currency.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Stop offering a currency; documents already written in it keep it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    let base = base_of(&ctx).await?;
                    ctx.remember(&get(ctx.handle(), &at.id, &base).await?);
                    out(set_in_use(ctx.handle(), at, false, &base).await?)
                })
            },
        },
        ActionDef {
            name: "currency.rates",
            permission: "currency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of exchange rates, the newest day first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let of: RatesOf = xlarge_platform::wire::read(input)?;
                    out(rates(ctx.handle(), page, of).await?)
                })
            },
        },
        ActionDef {
            name: "currency.set_rate",
            permission: "currency.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Type what one of a currency was worth in the workspace's own on a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SettingRate = xlarge_platform::wire::read(input)?;
                    let base = base_of(&ctx).await?;
                    let today = ctx.today().to_string();
                    let who = ctx.principal().user.clone();
                    out(set_rate(ctx.handle(), input, &base, &today, &who).await?)
                })
            },
        },
        ActionDef {
            name: "currency.source",
            permission: "currency.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Where the Central Bank's daily rates are read from, and the bulletin last read",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let source = crate::central_bank::source(ctx.handle()).await?;
                    let can_fetch =
                        source.url.is_some() && crate::central_bank::check_base(&ctx).await.is_ok();
                    let mut value = out(source)?;
                    value["canFetch"] = can_fetch.into();
                    Ok(value)
                })
            },
        },
        ActionDef {
            name: "currency.set_source",
            permission: "currency.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The address of the Central Bank's daily rates; empty turns reading off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input = xlarge_platform::wire::read(input)?;
                    out(crate::central_bank::set_source(
                        &ctx,
                        &xlarge_platform::egress::current(),
                        input,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "currency.fetch_rates",
            permission: "currency.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Read the Central Bank's bulletin now into each offered currency's rate for its day",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let fetched =
                        crate::central_bank::fetch(&ctx, &xlarge_platform::egress::current())
                            .await?;
                    let answer = serde_json::to_value(&fetched)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    // Off, nothing was read and nothing changed.
                    Ok(if fetched.off {
                        xlarge_platform::registry::unchanged(answer)
                    } else {
                        answer
                    })
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["currency.fetch_rates", "currency.set_source"],
    };
