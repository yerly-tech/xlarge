//! Subscriptions (spec 018): a customer's standing order for one product at a
//! price, every month or every year, ABO-2026-0001.
//!
//! A draft, then active, then cancelled; while active its quantity, price and
//! period change at the version read. When its day comes, the daily job writes
//! that period's sales order as a draft for a person to confirm — its VAT and
//! price are looked at before it reserves stock or opens work — and moves the
//! day on by one period; a person can write the next one now. One that cannot
//! be written is left for the next run and the others go on. One order per
//! subscription and period, held by a record whose id is the pair. The list
//! says what the active ones bring in a month (MRR) and how many are active
//! and how many are drafts.

use chrono::{Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{ids, series};

use crate::actions::{
    a_price, a_quantity, base_of, currency_named, customer_named, item_named, places_of, tidy,
    vat_named,
};
use crate::model::{At, ById};

/// The subscription series: ABO-2026-0001, counted again each year.
pub const SERIES: &str = "sales.subscription";

const FIELDS: &str = "record::id(id) AS id, code, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     record::id(partner) AS partner, \
     partner.name AS partner_name, product.sku AS product, description, unit, qty, \
     unit_price, vat_code, currency, period, start_on, next_on, periods, state, note, \
     IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson, version";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionRow {
    pub id: String,
    pub code: String,
    /// The company its orders belong to, `company:the` before the field.
    pub company: String,
    pub partner: String,
    pub partner_name: String,
    /// The product's SKU.
    pub product: String,
    pub description: String,
    pub unit: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_code: String,
    pub currency: String,
    /// `monthly` or `yearly`.
    pub period: String,
    pub start_on: String,
    pub next_on: String,
    /// How many periods it has written.
    pub periods: i64,
    pub state: String,
    pub note: Option<String>,
    pub salesperson: Option<String>,
    pub version: i64,
}

/// An order a subscription wrote, as a link.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct WrittenOrder {
    pub id: String,
    pub code: String,
    pub period_on: String,
    pub state: String,
}

/// One subscription, the orders it wrote, and what it may do now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    #[serde(flatten)]
    pub row: SubscriptionRow,
    pub orders: Vec<WrittenOrder>,
    pub draft: bool,
    pub active: bool,
    /// Its quantity, price and period may change: a draft or an active one.
    pub open: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSubscription {
    pub partner: String,
    /// The product's SKU.
    pub product: String,
    pub qty: Decimal,
    /// The list price when left out and the subscription is in the
    /// workspace's own currency.
    #[serde(default)]
    pub unit_price: Option<Decimal>,
    #[serde(default)]
    pub vat_code: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    pub period: String,
    /// The first day an order is written for; today when left out.
    #[serde(default)]
    pub start_on: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub qty: Option<Decimal>,
    #[serde(default)]
    pub unit_price: Option<Decimal>,
    #[serde(default)]
    pub period: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
}

/// What the subscriptions bring in a month, in the workspace's currency.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Figures {
    pub mrr: Decimal,
    pub currency: String,
    pub active: i64,
    pub draft: i64,
    /// Active ones in another currency with no rate yet: left out of `mrr`.
    pub unrated: i64,
}

/// What one run of the job did: the orders it wrote, and the subscriptions
/// whose next order could not be written.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Renewed {
    pub written: usize,
    /// The ids of the orders written, in the order they were written.
    pub orders: Vec<String>,
    pub failed: Vec<NotRenewed>,
}

/// A subscription that was due and got no order, and why.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotRenewed {
    pub id: String,
    pub code: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to(subscription: &Subscription) -> Result<serde_json::Value> {
    let mut answer = out(subscription)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:sales.subscription",
        "about": { "id": subscription.row.id },
    });
    Ok(answer)
}

fn a_period(period: &str) -> Result<String> {
    match period.trim() {
        "monthly" | "yearly" => Ok(period.trim().to_string()),
        _ => Err(AppError::new("sales.no_such_period").on_field("period")),
    }
}

fn a_day(day: &str, field: &'static str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(day.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("sales.not_a_day").on_field(field))
}

/// The day of period `n` (from nought) of a subscription that started on
/// `start`: counted from the start, so the 31st stays the 31st after a short
/// month instead of drifting to the 28th.
pub fn period_day(start: &str, period: &str, n: i64) -> Result<String> {
    let start = a_day(start, "startOn")?;
    let months = u32::try_from(n)
        .ok()
        .and_then(|n| n.checked_mul(if period == "yearly" { 12 } else { 1 }))
        .ok_or_else(|| AppError::new("sales.period_out_of_range"))?;
    start
        .checked_add_months(Months::new(months))
        .map(|day| day.format("%Y-%m-%d").to_string())
        .ok_or_else(|| AppError::new("sales.period_out_of_range"))
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "ABO-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// The company session cannot read `app_user` (spec 177). The address is
/// resolved afterwards, on the editor connection.
async fn names(handle: &Handle, row: &mut SubscriptionRow) {
    if let Some(person) = row.salesperson.clone() {
        row.salesperson = Some(crate::wall::address(handle, &person).await);
    }
}

async fn row(handle: &Handle, id: &str) -> Result<SubscriptionRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('sales_subscription', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<SubscriptionRow> = response.take(0).map_err(AppError::from)?;
    let mut found =
        found.ok_or_else(|| AppError::not_found("sales.no_such_subscription").on_field("id"))?;
    names(handle, &mut found).await;
    Ok(found)
}

/// One subscription and the orders it wrote, newest first.
pub async fn get(handle: &Handle, id: &str) -> Result<Subscription> {
    let row = row(handle, id).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, period_on, state FROM sales_order
             WHERE subscription = type::record('sales_subscription', $id)
               AND {READ_IN}
             ORDER BY period_on DESC"
        ))
        .bind(("id", row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let orders: Vec<WrittenOrder> = response.take(0).map_err(AppError::from)?;
    Ok(Subscription {
        draft: row.state == "draft",
        active: row.state == "active",
        open: row.state != "cancelled",
        orders,
        row,
    })
}

/// A new draft subscription for a customer.
pub async fn create(ctx: &Ctx, input: NewSubscription) -> Result<Subscription> {
    let handle = ctx.handle();
    let partner = customer_named(handle, &input.partner).await?;
    let base = base_of(ctx).await?;
    let currency = currency_named(handle, input.currency.as_deref(), &base).await?;
    let item = item_named(ctx, None, Some(&input.product), None)
        .await?
        .ok_or_else(|| AppError::new("field.required").on_field("product"))?;
    a_quantity(input.qty, false)?;
    let unit_price = match input.unit_price {
        Some(price) => price,
        None => item
            .price
            .filter(|_| currency == base)
            .ok_or_else(|| AppError::new("sales.price_required").on_field("unitPrice"))?,
    };
    a_price(unit_price)?;
    let vat_code = tidy(input.vat_code)
        .or_else(|| item.vat.clone())
        .ok_or_else(|| AppError::new("sales.vat_required").on_field("vatCode"))?;
    let vat = vat_named(handle, &vat_code).await?;
    let period = a_period(&input.period)?;
    let start_on = match tidy(input.start_on) {
        Some(day) => a_day(&day, "startOn")?.format("%Y-%m-%d").to_string(),
        None => ctx.today().to_string(),
    };
    the_series(handle).await?;
    let company = company::write_company(handle, None)?;
    let period_key = start_on[..4].to_owned();
    let take = series::taking(SERIES, &period_key, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, SERIES, &period_key, async {
        handle
            .conn()
            .query("SELECT VALUE code FROM sales_subscription")
            .await?
            .check()
    })
    .await?;
    let id = ids::new_id();
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('sales_subscription', $id) SET
                 company = type::record('company', $company),
                 code = $code, partner = type::record('partner', $partner),
                 product = type::record('product', $product), description = $description,
                 unit = $unit ?? NONE, qty = type::decimal($qty),
                 unit_price = type::decimal($unit_price), vat_code = $vat_code,
                 currency = $currency, period = $period, start_on = $start_on,
                 next_on = $start_on, note = $note ?? NONE,
                 salesperson = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("partner", partner)
        .bind("product", item.id)
        .bind("description", format!("{} {}", item.code, item.name))
        .bind("unit", item.unit)
        .bind("qty", input.qty.to_string())
        .bind("unit_price", unit_price.to_string())
        .bind("vat_code", vat.code)
        .bind("currency", currency)
        .bind("period", period)
        .bind("start_on", start_on)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(handle, &id).await
}

/// Change a draft's or an active subscription's quantity, price, period or
/// note, at the version read. The next order takes the new terms; a period
/// already written keeps the ones it was written with.
pub async fn update(ctx: &Ctx, change: SubscriptionChange) -> Result<Subscription> {
    let handle = ctx.handle();
    if let Some(qty) = change.qty {
        a_quantity(qty, false)?;
    }
    if let Some(price) = change.unit_price {
        a_price(price)?;
    }
    let period = change.period.as_deref().map(a_period).transpose()?;
    let found = row(handle, &change.id).await?;
    if found.version != change.version {
        return Err(AppError::conflict("sales.stale").on_field("version"));
    }
    // A new period counts from the next day due, which becomes its start, so
    // its days follow from there rather than from the old period's first.
    let restart = period
        .as_ref()
        .is_some_and(|period| *period != found.period);
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('sales_subscription', $id) SET
                 qty = IF ($qty ?? NONE) = NONE THEN qty ELSE type::decimal($qty) END,
                 unit_price = IF ($unit_price ?? NONE) = NONE THEN unit_price
                              ELSE type::decimal($unit_price) END,
                 period = $period ?? period,
                 start_on = IF $restart THEN next_on ELSE start_on END,
                 periods = IF $restart THEN 0 ELSE periods END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"sales.stale\",\"field\":\"version\"}}' }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("qty", change.qty.map(|qty| qty.to_string()))
        .bind(
            "unit_price",
            change.unit_price.map(|price| price.to_string()),
        )
        .bind("period", period)
        .bind("restart", restart)
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .run()
        .await?;
    get(handle, &found.id).await
}

async fn set_state(ctx: &Ctx, at: At, state: &str) -> Result<Subscription> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("sales.stale").on_field("version"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('sales_subscription', $id) SET
                 state = $state, version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"sales.stale\",\"field\":\"version\"}}' }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("version", at.version)
        .bind("state", state.to_string())
        .run()
        .await?;
    get(handle, &found.id).await
}

pub async fn activate(ctx: &Ctx, at: At) -> Result<Subscription> {
    set_state(ctx, at, "active").await
}

pub async fn cancel(ctx: &Ctx, at: At) -> Result<Subscription> {
    set_state(ctx, at, "cancelled").await
}

/// Write the order for the next period of an active subscription, and move its
/// day on. Answers the order's id, or none for a period that already has its
/// order: the record named after the pair is there, and nothing is written.
async fn write_next(ctx: &Ctx, found: &SubscriptionRow) -> Result<Option<String>> {
    let handle = ctx.handle();
    if found.state != "active" {
        return Err(AppError::new("sales.subscription_not_active").on_field("state"));
    }
    let period_on = found.next_on.clone();
    let next_on = period_day(&found.start_on, &found.period, found.periods + 1)?;
    // Written already: the record named after the pair is there. Two writers
    // at once both pass this, and the second is refused by that record's id.
    let mut response = handle
        .conn()
        .query("SELECT VALUE id FROM type::record('sales_subscription_period', [$sub, $on])")
        .bind(("sub", found.id.clone()))
        .bind(("on", period_on.clone()))
        .await
        .map_err(AppError::from)?;
    let there: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if !there.is_empty() {
        return Ok(None);
    }
    let vat = vat_named(handle, &found.vat_code).await?;
    // The order is its subscription's company's, not the session's: the daily
    // job runs with no company of its own, and a person writing one now may be
    // working in another. A company this request cannot see is refused.
    let company = company::write_company(handle, Some(&found.company))?;
    let key = crate::orders::the_series(handle, &company).await?;
    let period_key = period_on[..4].to_owned();
    let take = series::taking(&key, &period_key, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, &key, &period_key, async {
        handle
            .conn()
            .query(
                "SELECT VALUE code FROM sales_order
             WHERE company = type::record('company', $company)",
            )
            .bind(("company", company.clone()))
            .await?
            .check()
    })
    .await?;
    let id = ids::new_id();
    handle
        .guarded(format!(
            "LET $sub = type::record('sales_subscription', $sub_id);
             {take}
             CREATE type::record('sales_subscription_period', [$sub_id, $period_on]) SET
                 sales_order = type::record('sales_order', $id);
             CREATE type::record('sales_order', $id) SET
                 company = type::record('company', $company),
                 code = $code, partner = $sub.partner, currency = $sub.currency,
                 note = $sub.note, subscription = $sub, period_on = $period_on,
                 salesperson = $sub.salesperson ?? $sub.created_by,
                 created_by = type::record('app_user', $by);
             CREATE sales_order_line SET
                 sales_order = type::record('sales_order', $id), position = 1,
                 panel = NONE, product = $sub.product,
                 description = $sub.description + ' (' + $period_on + ')',
                 qty = $sub.qty, unit = $sub.unit, unit_price = $sub.unit_price,
                 discount = 0dec, vat_code = $sub.vat_code, vat_rate = type::decimal($vat_rate);
             UPDATE $sub SET periods = periods + 1, next_on = $next_on, version = version + 1;"
        ))
        .bind("sub_id", found.id.clone())
        .bind("company", company)
        .bind("period_on", period_on)
        .bind("next_on", next_on)
        .bind("vat_rate", vat.rate.to_string())
        .bind("id", id.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    Ok(Some(id))
}

/// "Write it now": the next period's order for one active subscription.
pub async fn write_now(ctx: &Ctx, at: ById) -> Result<Subscription> {
    let found = row(ctx.handle(), &at.id).await?;
    write_next(ctx, &found).await?;
    get(ctx.handle(), &found.id).await
}

/// The daily job: for every active subscription whose day has come, the order
/// of each period due up to today. Run twice on a day, it writes nothing more.
/// One whose order cannot be written is named in the answer and the others go
/// on. A person's own call sees the companies they are in and no other.
pub async fn renew(ctx: &Ctx) -> Result<Renewed> {
    let handle = ctx.handle();
    let today = ctx.today().to_string();
    let (open, companies) = company::bound(handle);
    let mut done = Renewed::default();
    // Still due after this run was through with them: left out of the next
    // read of the list, or it would never come back empty.
    let mut left: Vec<String> = Vec::new();
    loop {
        let mut response = handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT {FIELDS} FROM sales_subscription
                 WHERE state = 'active' AND next_on <= $today
                   AND record::id(id) NOT IN $left AND {READ_IN}
                 ORDER BY next_on LIMIT 100"
            ))
            .bind(("today", today.clone()))
            .bind(("left", left.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?;
        let due: Vec<SubscriptionRow> = response.take(0).map_err(AppError::from)?;
        if due.is_empty() {
            return Ok(done);
        }
        for found in due {
            match write_next(ctx, &found).await {
                Ok(Some(order)) => {
                    done.written += 1;
                    done.orders.push(order);
                }
                // Another writer had this period first, and its day moves on
                // with that order: a later period is the next run's.
                Ok(None) => left.push(found.id),
                Err(err) => {
                    tracing::warn!(
                        tenant = ctx.tenant().as_str(),
                        subscription = found.id,
                        code = err.code,
                        "a subscription's order could not be written; the others go on"
                    );
                    left.push(found.id.clone());
                    done.failed.push(NotRenewed {
                        id: found.id,
                        code: err.code,
                    });
                }
            }
        }
    }
}

/// A page of subscriptions, newest first, found by number or customer.
pub async fn list(handle: &Handle, page: Page) -> Result<Listing<SubscriptionRow>> {
    let mut conditions: Vec<&str> = Vec::new();
    let mut binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    company::extend_binds(handle, &mut binds);
    conditions.push(READ_IN);
    let mut listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "sales_subscription",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &SubscriptionRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    for row in &mut listing.rows {
        names(handle, row).await;
    }
    Ok(listing)
}

/// What the active subscriptions bring in a month: a yearly one as a twelfth,
/// another currency at its latest rate today; and the counts.
pub async fn figures(ctx: &Ctx) -> Result<Figures> {
    #[derive(Deserialize, SurrealValue)]
    struct Live {
        qty: Decimal,
        unit_price: Decimal,
        currency: String,
        period: String,
    }
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT qty, unit_price, currency, period FROM sales_subscription
                 WHERE state = 'active' AND {READ_IN};
             RETURN count(SELECT id FROM sales_subscription WHERE state = 'active' AND {READ_IN});
             RETURN count(SELECT id FROM sales_subscription WHERE state = 'draft' AND {READ_IN});",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let live: Vec<Live> = response.take(0).map_err(AppError::from)?;
    let active: Option<i64> = response.take(1).map_err(AppError::from)?;
    let draft: Option<i64> = response.take(2).map_err(AppError::from)?;
    let base = base_of(ctx).await?;
    let today = ctx.today().to_string();
    let (mut mrr, mut unrated) = (Decimal::ZERO, 0);
    for one in live {
        let mut monthly = one.qty * one.unit_price;
        if one.period == "yearly" {
            monthly /= Decimal::from(12);
        }
        if one.currency != base {
            match xlarge_module_currency::published::rate_on(handle, &one.currency, &today).await? {
                Some(rate) => monthly *= rate.rate,
                None => {
                    unrated += 1;
                    continue;
                }
            }
        }
        mrr += monthly;
    }
    let places = places_of(handle, &base).await?;
    let mut mrr = xlarge_platform::money::Rounding::HalfUp.apply(mrr, places);
    mrr.rescale(places);
    Ok(Figures {
        mrr,
        currency: base,
        active: active.unwrap_or(0),
        draft: draft.unwrap_or(0),
        unrated,
    })
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.subscriptions",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of subscriptions, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    out(&list(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "sales.subscription_figures",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What the active subscriptions bring in a month, and how many there are",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&figures(&ctx).await?) }),
        },
        ActionDef {
            name: "sales.subscription",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One subscription and the orders it wrote",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "sales.create_subscription",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new draft subscription: a customer, a product, a price, a period",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSubscription = xlarge_platform::wire::read(input)?;
                    leading_to(&create(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_subscription",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a subscription's quantity, price, period or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: SubscriptionChange = xlarge_platform::wire::read(input)?;
                    out(&update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "sales.activate_subscription",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Start a draft subscription: its orders are written when their day comes",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(&activate(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "sales.cancel_subscription",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a subscription: no more orders are written for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(&cancel(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "sales.write_subscription_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Write the next period's order of an active subscription now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&write_now(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "sales.renew_subscriptions",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write the orders of every active subscription whose day has come",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let done = renew(&ctx).await?;
                    let answer = out(&done)?;
                    // Looked for every hour: a run that wrote no order and
                    // failed at none has nothing to tell the chain.
                    Ok(if done.written == 0 && done.failed.is_empty() {
                        xlarge_platform::registry::unchanged(answer)
                    } else {
                        answer
                    })
                })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::period_day;

    #[test]
    fn a_month_counts_from_the_first_day_and_does_not_drift() {
        let days: Vec<String> = (0..4)
            .map(|n| period_day("2026-01-31", "monthly", n).expect("a day"))
            .collect();
        assert_eq!(
            days,
            ["2026-01-31", "2026-02-28", "2026-03-31", "2026-04-30"]
        );
        assert_eq!(
            period_day("2024-02-29", "yearly", 1).expect("a day"),
            "2025-02-28"
        );
        assert_eq!(
            period_day("2024-02-29", "yearly", 4).expect("a day"),
            "2028-02-29"
        );
    }
}
