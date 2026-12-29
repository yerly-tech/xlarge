//! Sales targets and a salesperson's month (spec 018).
//!
//! A target is a person's amount for a month (`YYYY-MM`), in the workspace's
//! currency, with the commission rate paid on what they sell. Their month is
//! the orders confirmed in it under their name — net, without VAT, each at
//! the rate of the day it was confirmed — until invoices exist (spec 020),
//! when it becomes what was invoiced. Commission is shown, never booked: the
//! ledger is P6.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::actions::{base_of, places_of};

/// One person's target for a month.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    /// The person's e-mail, which is how they sign in.
    pub person: String,
    pub name: String,
    pub month: String,
    pub amount: Decimal,
    pub commission_rate: Option<Decimal>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTarget {
    pub person: String,
    pub month: String,
    pub amount: Decimal,
    #[serde(default)]
    pub commission_rate: Option<Decimal>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfMonth {
    #[serde(default)]
    pub month: Option<String>,
}

/// One salesperson's month.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Performance {
    pub person: String,
    pub name: String,
    pub orders: i64,
    /// Net, in the workspace's currency.
    pub revenue: Decimal,
    pub target: Option<Decimal>,
    /// Revenue as a share of the target, per cent, when there is one.
    pub reached: Option<Decimal>,
    pub commission_rate: Option<Decimal>,
    pub commission: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Month {
    pub month: String,
    pub currency: String,
    /// A page, as every list is, so the month's form narrows it the way a
    /// filter narrows any list: there is never a second page.
    pub rows: Vec<Performance>,
    pub next_cursor: Option<String>,
    /// Confirmed orders in another currency with no rate on their day: left
    /// out of the figures, and said so.
    pub unrated: i64,
}

/// Somebody who may sell: a person who signs in to this workspace.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Salesperson {
    pub email: String,
    pub name: String,
}

/// The people an order or a target may name, found by address or name: the
/// workspace's own people, read through the platform, so a salesperson picker
/// needs no right to manage people.
pub async fn salespeople(handle: &Handle, page: Page) -> Result<Listing<Salesperson>> {
    let listing = xlarge_platform::identity::people_for_work(handle, &page).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Salesperson {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn a_month(month: &str) -> Result<String> {
    let month = month.trim();
    let ok = month.len() == 7
        && month.as_bytes()[4] == b'-'
        && month[..4].chars().all(|c| c.is_ascii_digit())
        && matches!(month[5..].parse::<u32>(), Ok(1..=12));
    if ok {
        Ok(month.to_string())
    } else {
        Err(AppError::new("sales.not_a_month").on_field("month"))
    }
}

fn month_of(ctx: &Ctx, given: Option<&str>) -> Result<String> {
    match given.map(str::trim).filter(|month| !month.is_empty()) {
        Some(month) => a_month(month),
        None => Ok(ctx.today().to_string()[..7].to_string()),
    }
}

/// Set a person's target for a month: written, or written over.
pub async fn set_target(ctx: &Ctx, input: NewTarget) -> Result<Target> {
    let handle = ctx.handle();
    let month = a_month(&input.month)?;
    if input.amount < Decimal::ZERO {
        return Err(AppError::new("sales.target_below_zero").on_field("amount"));
    }
    if input
        .commission_rate
        .is_some_and(|rate| rate < Decimal::ZERO || rate > Decimal::ONE_HUNDRED)
    {
        return Err(AppError::new("sales.commission_out_of_range").on_field("commissionRate"));
    }
    let person = xlarge_platform::identity::get_user(handle, input.person.trim())
        .await
        .map_err(|_| {
            AppError::not_found("sales.no_such_person")
                .with("email", input.person.trim())
                .on_field("person")
        })?;
    handle
        .guarded(
            "UPSERT type::record('sales_target', [$person, $month]) SET
                 person = type::record('app_user', $person), month = $month,
                 amount = type::decimal($amount),
                 commission_rate = IF ($rate ?? NONE) = NONE THEN NONE
                                   ELSE type::decimal($rate) END,
                 version = (version ?? 0) + 1;",
        )
        .bind("person", person.id.clone())
        .bind("month", month.clone())
        .bind("amount", input.amount.to_string())
        .bind("rate", input.commission_rate.map(|rate| rate.to_string()))
        .run()
        .await?;
    Ok(Target {
        person: person.email,
        name: person.name,
        month,
        amount: input.amount,
        commission_rate: input.commission_rate,
    })
}

pub(crate) async fn targets_of(handle: &Handle, month: &str) -> Result<Vec<Target>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT person.email AS person, '' AS name, month, amount, commission_rate
             FROM sales_target WHERE month = $month ORDER BY person",
        )
        .bind(("month", month.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Each salesperson's month: their confirmed orders, the net in the
/// workspace's currency, the target, how much of it is reached, and the
/// commission. A person with a target and no orders is there with nought.
pub async fn month(ctx: &Ctx, of: OfMonth) -> Result<Month> {
    #[derive(Deserialize, SurrealValue)]
    struct Confirmed {
        id: String,
        currency: String,
        confirmed_on: String,
        person: String,
        name: String,
        loyalty_discount: i64,
    }
    let handle = ctx.handle();
    let month = month_of(ctx, of.month.as_deref())?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, currency, confirmed_on,
                    record::id(salesperson ?? created_by) AS person, '' AS name,
                    loyalty_discount ?? 0 AS loyalty_discount
             FROM sales_order
             WHERE state = 'confirmed' AND confirmed_on != NONE
               AND string::starts_with(confirmed_on, $month) AND {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("month", month.clone()))
        .await
        .map_err(AppError::from)?;
    let mut confirmed: Vec<Confirmed> = response.take(0).map_err(AppError::from)?;
    // `app_user` grants nothing to this session (spec 177). The address is
    // what a target is keyed by, and it is read on the editor connection.
    for order in &mut confirmed {
        order.person = crate::wall::address(handle, &order.person).await;
    }
    let base = base_of(ctx).await?;
    let base_places = places_of(handle, &base).await?;
    let mut rows: BTreeMap<String, Performance> = BTreeMap::new();
    let mut unrated = 0;
    for order in confirmed {
        let places = places_of(handle, &order.currency).await?;
        let lines = crate::orders::lines_of(handle, std::slice::from_ref(&order.id)).await?;
        let mut net =
            crate::totals::work_out_with_discount(lines, places, order.loyalty_discount)?.net;
        if order.currency != base {
            match xlarge_module_currency::published::rate_on(
                handle,
                &order.currency,
                &order.confirmed_on,
            )
            .await?
            {
                Some(rate) => net *= rate.rate,
                None => {
                    unrated += 1;
                    continue;
                }
            }
        }
        let row = rows
            .entry(order.person.clone())
            .or_insert_with(|| Performance {
                person: order.person.clone(),
                name: order.name.clone(),
                orders: 0,
                revenue: Decimal::ZERO,
                target: None,
                reached: None,
                commission_rate: None,
                commission: None,
            });
        row.orders += 1;
        row.revenue += net;
    }
    for target in targets_of(handle, &month).await? {
        let row = rows
            .entry(target.person.clone())
            .or_insert_with(|| Performance {
                person: target.person.clone(),
                name: target.name.clone(),
                orders: 0,
                revenue: Decimal::ZERO,
                target: None,
                reached: None,
                commission_rate: None,
                commission: None,
            });
        row.target = Some(target.amount);
        row.commission_rate = target.commission_rate;
    }
    // A person's name as the platform keeps it: the address is what a link
    // may read, and the name is asked of the platform once per person.
    for row in rows.values_mut() {
        if let Ok(user) = xlarge_platform::identity::get_user(handle, &row.person).await {
            row.name = user.name;
        }
    }
    let rows =
        rows.into_values()
            .map(|mut row| {
                let mut revenue = Rounding::HalfUp.apply(row.revenue, base_places);
                revenue.rescale(base_places);
                row.revenue = revenue;
                row.reached = row.target.filter(|target| !target.is_zero()).map(|target| {
                    Rounding::HalfUp.apply(revenue * Decimal::ONE_HUNDRED / target, 1)
                });
                row.commission = row.commission_rate.map(|rate| {
                    let mut paid =
                        Rounding::HalfUp.apply(revenue * rate / Decimal::ONE_HUNDRED, base_places);
                    paid.rescale(base_places);
                    paid
                });
                row
            })
            .collect();
    Ok(Month {
        month,
        currency: base,
        rows,
        next_cursor: None,
        unrated,
    })
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.salespeople",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The people an order or a target may name as its salesperson",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    out(&salespeople(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "sales.performance",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each salesperson's month: orders, net, target, reached share, commission",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: OfMonth = xlarge_platform::wire::read(input)?;
                    out(&month(&ctx, of).await?)
                })
            },
        },
        ActionDef {
            name: "sales.set_target",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a salesperson's target and commission rate for a month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTarget = xlarge_platform::wire::read(input)?;
                    out(&set_target(&ctx, input).await?)
                })
            },
        },
    ]
}
