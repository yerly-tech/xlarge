//! Sales targets and a salesperson's month (spec 018).
//!
//! A target is a person's amount for a month (`YYYY-MM`) in one company, in the
//! workspace's currency, with the commission rate paid on what they sell for
//! it. Their month is
//! the orders confirmed in it under their name — net, without VAT, each at
//! the rate of the day it was confirmed — until invoices exist (spec 020),
//! when it becomes what was invoiced. Commission is shown, never booked: the
//! ledger is P6.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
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

/// What the salesperson is chosen for.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Choosing {
    #[serde(default)]
    pub target: bool,
}

/// The people an order or a target may name, found by address or name: the
/// workspace's own people, read through the platform, so a salesperson picker
/// needs no right to manage people.
///
/// A target is of the company being worked in, and offers its people alone.
pub async fn salespeople(
    handle: &Handle,
    page: Page,
    choosing: Choosing,
) -> Result<Listing<Salesperson>> {
    let listing = if choosing.target {
        xlarge_platform::identity::people_for_work_in(handle, &page, None).await?
    } else {
        xlarge_platform::identity::people_for_work(handle, &page).await?
    };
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

/// Set a person's target for a month in the company this request works in:
/// written, or written over.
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
    // Somebody of the target's own company: another's would not see it.
    let company = company::write_company(handle, None)?;
    let person = xlarge_platform::identity::person_for_work(handle, &input.person, &company)
        .await
        .map_err(|_| {
            AppError::not_found("sales.no_such_person")
                .with("email", input.person.trim())
                .on_field("person")
        })?;
    handle
        .guarded(
            "LET $kept = (SELECT VALUE record::id(id) FROM sales_target
                 WHERE person = type::record('app_user', $person) AND month = $month
                   AND company = type::record('company', $company))[0]
                 ?? [$person, $month, $company];
             UPSERT type::record('sales_target', $kept) SET
                 company = type::record('company', $company),
                 person = type::record('app_user', $person), month = $month,
                 amount = type::decimal($amount),
                 commission_rate = IF ($rate ?? NONE) = NONE THEN NONE
                                   ELSE type::decimal($rate) END,
                 version = (version ?? 0) + 1;",
        )
        .bind("person", person.id.clone())
        .bind("company", company)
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

/// The company of the targets from before they kept one, given once: the one
/// company its person's orders of the month were confirmed in, else the one
/// company they are in, else the first.
pub(crate) async fn give_old_targets_a_company(handle: &Handle) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Old {
        person: String,
        month: String,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(person) AS person, month FROM sales_target
                     WHERE company = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = response.take(0).map_err(AppError::from)?;
    if old.is_empty() {
        return Ok(());
    }
    let mut given: BTreeMap<String, String> = BTreeMap::new();
    if xlarge_platform::registry::tells_companies_apart(handle).await? {
        for Old { person, month } in old {
            let mut response = handle
                .conn()
                .query(
                    "RETURN array::distinct(SELECT VALUE
                             record::id(company ?? type::record('company', 'the'))
                         FROM sales_order
                         WHERE state = 'confirmed' AND confirmed_on != NONE
                           AND string::starts_with(confirmed_on, $month)
                           AND (salesperson ?? created_by) = type::record('app_user', $person))",
                )
                .bind(("month", month.clone()))
                .bind(("person", person.clone()))
                .await
                .map_err(AppError::from)?;
            let mut of: Vec<String> = response.take(0).map_err(AppError::from)?;
            if of.is_empty() {
                of = xlarge_platform::identity::companies_of(handle, &person).await?;
            }
            if let [only] = of.as_slice() {
                given.insert(format!("{person}:{month}"), only.clone());
            }
        }
    }
    handle
        .guarded(
            "UPDATE sales_target SET company = type::record('company',
                     $given[string::concat(record::id(person), ':', month)] ?? 'the')
                 WHERE company = NONE;",
        )
        .bind("given", given)
        .run()
        .await?;
    Ok(())
}

/// What one company set for a person and a month.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub struct CompanyTarget {
    /// The person's address.
    pub person: String,
    pub company: String,
    pub amount: Decimal,
    pub commission_rate: Option<Decimal>,
}

/// The targets of a month in the companies this request reads: one a person
/// and company.
pub(crate) async fn targets_of(handle: &Handle, month: &str) -> Result<Vec<CompanyTarget>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(person) AS person,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    amount, commission_rate
             FROM sales_target WHERE month = $month{READ_AND}"
        ))
        .bind(("month", month.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut targets: Vec<CompanyTarget> = response.take(0).map_err(AppError::from)?;
    for target in &mut targets {
        target.person = crate::wall::address(handle, &target.person).await;
    }
    Ok(targets)
}

/// A person's month against what their companies set for it.
#[derive(Debug, Clone, Default)]
pub struct Against {
    pub target: Option<Decimal>,
    /// The share of the target reached, per cent, when there is one to reach.
    pub reached: Option<Decimal>,
    /// The rate, where every company of the month pays the same one.
    pub commission_rate: Option<Decimal>,
    pub commission: Option<Decimal>,
}

/// Weigh what one person made in each company against that company's target:
/// what they made in a company that set none counts towards nobody's.
pub fn against(
    person: &str,
    targets: &[CompanyTarget],
    made: &BTreeMap<String, Decimal>,
    places: u32,
) -> Against {
    let whole = |amount: Decimal| {
        let mut amount = Rounding::HalfUp.apply(amount, places);
        amount.rescale(places);
        amount
    };
    let mine: Vec<(&CompanyTarget, Decimal)> = targets
        .iter()
        .filter(|target| target.person == person)
        .map(|target| {
            (
                target,
                made.get(&target.company).copied().unwrap_or_default(),
            )
        })
        .collect();
    let Some((first, _)) = mine.first() else {
        return Against::default();
    };
    let target: Decimal = mine.iter().map(|(target, _)| target.amount).sum();
    let counted = whole(mine.iter().map(|(_, made)| *made).sum());
    let paid: Vec<Decimal> = mine
        .iter()
        .filter_map(|(target, made)| {
            let rate = target.commission_rate?;
            Some(whole(whole(*made) * rate / Decimal::ONE_HUNDRED))
        })
        .collect();
    Against {
        target: Some(target),
        reached: (!target.is_zero())
            .then(|| Rounding::HalfUp.apply(counted * Decimal::ONE_HUNDRED / target, 1)),
        commission_rate: first.commission_rate.filter(|_| {
            mine.iter()
                .all(|(target, _)| target.commission_rate == first.commission_rate)
        }),
        commission: (!paid.is_empty()).then(|| paid.into_iter().sum()),
    }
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
        company: String,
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
                    record::id(company ?? type::record('company', 'the')) AS company,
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
    let mut sold: BTreeMap<String, BTreeMap<String, Decimal>> = BTreeMap::new();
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
        *sold
            .entry(order.person)
            .or_default()
            .entry(order.company)
            .or_default() += net;
    }
    let targets = targets_of(handle, &month).await?;
    for target in &targets {
        rows.entry(target.person.clone())
            .or_insert_with(|| Performance {
                person: target.person.clone(),
                name: String::new(),
                orders: 0,
                revenue: Decimal::ZERO,
                target: None,
                reached: None,
                commission_rate: None,
                commission: None,
            });
    }
    // A person's name as the platform keeps it: the address is what a link
    // may read, and the name is asked of the platform once per person.
    for row in rows.values_mut() {
        if let Ok(user) = xlarge_platform::identity::get_user(handle, &row.person).await {
            row.name = user.name;
        }
    }
    let rows = rows
        .into_values()
        .map(|mut row| {
            let mut revenue = Rounding::HalfUp.apply(row.revenue, base_places);
            revenue.rescale(base_places);
            row.revenue = revenue;
            let made = sold.get(&row.person).cloned().unwrap_or_default();
            let against = against(&row.person, &targets, &made, base_places);
            row.target = against.target;
            row.reached = against.reached;
            row.commission_rate = against.commission_rate;
            row.commission = against.commission;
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
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let choosing = xlarge_platform::wire::read(input)?;
                    out(&salespeople(ctx.handle(), page, choosing).await?)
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
