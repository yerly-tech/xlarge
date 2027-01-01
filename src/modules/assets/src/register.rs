//! The fixed-asset register (spec 114): assets with their category, cost,
//! salvage and useful life, in repair and back, retired; and whose custody
//! each is in, one person at a time, with the history kept.
//!
//! The asset's own row is the guard of its custody: a hand-over moves its
//! holder at the version read, in the same transaction as it ends the one
//! before and starts the new, so two at once meet on that record and one
//! holder is left (`just rehearse custody`).

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::categories;
use crate::model::{
    Asset, AssetChange, AssetFilter, AssetRow, At, Custody, CustodyShown, HandingOver, Listed,
    NewAsset, Retiring,
};
use crate::plan;

pub(crate) const FIELDS: &str = "record::id(id) AS id, code, name, \
     record::id(category) AS category, category.name AS category_name, \
     category.expense_account AS expense_account, \
     category.depreciation_account AS depreciation_account, acquired_on, first_month, first_month_chosen, cost, salvage, \
     life_months, state, retired_on, holder, note, created_at, version";

const STALE: &str = "{\"code\":\"assets.stale\",\"field\":\"version\"}";

pub(crate) fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("assets.stale")
        .with("id", id)
        .on_field("version")
}

pub fn a_day(day: &str, field: &str) -> Result<String> {
    let day = day.trim();
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|_| day.to_string())
        .map_err(|_| AppError::new("assets.bad_day").on_field(field))
}

pub async fn row(handle: &Handle, id: &str) -> Result<AssetRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('fixed_asset', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<AssetRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("assets.no_such_asset").with("id", id))
}

async fn name_of(handle: &Handle, card: Option<&str>) -> Result<Option<String>> {
    match card {
        Some(card) => Ok(xlarge_module_employees::published::card(handle, card)
            .await?
            .map(|found| found.name)),
        None => Ok(None),
    }
}

async fn listed(
    ctx: &Ctx,
    row: AssetRow,
    places: u32,
) -> Result<(Listed, Vec<crate::model::PlanMonth>)> {
    let holder_name = name_of(ctx.handle(), row.holder.as_deref()).await?;
    let posted = plan::posted_months(ctx.handle(), &row.id).await?;
    let mut months = plan::plan(&row, &posted, places);
    let pending = plan::classify(ctx, &row, &mut months).await?;
    let book_value = plan::value_at(&row, &months, &today(ctx));
    Ok((
        Listed {
            pending,
            row,
            holder_name,
            book_value,
        },
        months,
    ))
}

fn live(row: &AssetRow) -> bool {
    row.state != "retired"
}

/// One asset, with its plan, who held it, and what may be done with it now.
pub async fn asset(ctx: &Ctx, id: &str) -> Result<Asset> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let (listed, months) = listed(ctx, row, plan::places(ctx).await?).await?;
    let row = &listed.row;
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, employee, from_day, until_day, note,
                    by.email AS by
                 FROM asset_custody WHERE asset = type::record('fixed_asset', $id)
                 ORDER BY from_day DESC, at DESC",
        )
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Custody> = found.take(0).map_err(AppError::from)?;
    let mut custody = Vec::new();
    for one in rows {
        let employee_name = name_of(handle, Some(&one.employee))
            .await?
            .unwrap_or_else(|| one.employee.clone());
        custody.push(CustodyShown {
            row: one,
            employee_name,
        });
    }
    let state = row.state.clone();
    let held = row.holder.is_some();
    let live = live(row);
    let unposted = !months.iter().any(|m| m.posted);
    Ok(Asset {
        needs_review: listed.pending > 0,
        unposted,
        plan: months,
        custody,
        active: state == "active",
        in_repair: state == "in_repair",
        live,
        edit_basis: live && unposted,
        held,
        listed,
    })
}

/// The register, newest first: by state, searched by code and name.
pub async fn list(ctx: &Ctx, filter: AssetFilter) -> Result<Listing<Listed>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(code_key CONTAINS fn::fold_key($query) OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    company::extend_binds(ctx.handle(), &mut binds);
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "fixed_asset",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &AssetRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let places = plan::places(ctx).await?;
    let mut rows = Vec::new();
    for row in listing.rows {
        rows.push(listed(ctx, row, places).await?.0);
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

fn amounts(cost: Decimal, salvage: Decimal, life: i64) -> Result<()> {
    if cost <= Decimal::ZERO {
        return Err(AppError::new("assets.cost_positive").on_field("cost"));
    }
    if salvage < Decimal::ZERO || salvage >= cost {
        return Err(AppError::new("assets.salvage_below_cost").on_field("salvage"));
    }
    if !(1..=1200).contains(&life) {
        return Err(AppError::new("assets.bad_life").on_field("lifeMonths"));
    }
    Ok(())
}

/// A new asset, active, in nobody's custody.
pub async fn create(ctx: &Ctx, input: NewAsset) -> Result<Asset> {
    let handle = ctx.handle();
    let code = tidy(Some(input.code))
        .ok_or_else(|| AppError::new("assets.code_needed").on_field("code"))?;
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("assets.name_needed").on_field("name"))?;
    let category = categories::named(handle, &input.category).await?;
    let acquired_on = a_day(&input.acquired_on, "acquiredOn")?;
    let chosen = tidy(input.first_month);
    let first_month_chosen = chosen.is_some();
    let first_month = chosen.unwrap_or_else(|| acquired_on[..7].to_string());
    if first_month.len() != 7
        || plan::a_month(&first_month).is_err()
        || first_month.as_str() < &acquired_on[..7]
    {
        return Err(AppError::new("assets.bad_month").on_field("firstMonth"));
    }
    let salvage = input.salvage.unwrap_or(Decimal::ZERO);
    amounts(input.cost, salvage, input.life_months)?;
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM fixed_asset
                 WHERE code_key = fn::fold_key($code)
                   AND record::id(company ?? type::record('company', 'the')) = $company) > 0 {
                 THROW '{\"code\":\"assets.code_taken\",\"field\":\"code\"}'
             };
             CREATE type::record('fixed_asset', $id) SET code = $code, name = $name,
                 company = type::record('company', $company),
                 category = type::record('asset_category', $category), acquired_on = $acquired_on, first_month = $first_month, first_month_chosen = $first_month_chosen,
                 cost = <decimal> $cost, salvage = <decimal> $salvage, life_months = $life,
                 note = $note ?? NONE, created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("company", company)
        .bind("code", code)
        .bind("name", name)
        .bind("category", category)
        .bind("first_month",first_month)
        .bind("first_month_chosen",first_month_chosen)
        .bind("acquired_on", acquired_on)
        .bind("cost", input.cost.to_string())
        .bind("salvage", salvage.to_string())
        .bind("life", input.life_months)
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await?;
    asset(ctx, &id).await
}

/// An asset's name and note at the version read where one is sent; its
/// category, day, cost, salvage and life too until a month of it is in the
/// books. Never its state or its holder.
pub async fn update(ctx: &Ctx, change: AssetChange) -> Result<Asset> {
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    ctx.remember(&was);
    if !live(&was) {
        return Err(AppError::new("assets.final").on_field("state"));
    }
    let category = match change.category {
        Some(category) => Some(categories::named(handle, &category).await?),
        None => None,
    };
    let acquired_on = change
        .acquired_on
        .as_deref()
        .map(|day| a_day(day, "acquiredOn"))
        .transpose()?;
    let purchase = &acquired_on.as_deref().unwrap_or(&was.acquired_on)[..7];
    // Older cards only stored the value. A later month was always chosen.
    // A legacy card with no boundary stays subject to review.
    let chosen = tidy(change.first_month);
    let first_month_chosen = chosen.is_some()
        || was.first_month_chosen.unwrap_or_else(|| {
            was.first_month
                .as_deref()
                .is_some_and(|m| m != &was.acquired_on[..7])
        });
    let first_month = match chosen {
        Some(month) => Some(month),
        None if !first_month_chosen && was.first_month.is_some() => Some(purchase.to_owned()),
        None => was.first_month.clone(),
    };
    if let Some(month) = &first_month
        && (month.len() != 7 || plan::a_month(month).is_err() || month.as_str() < purchase)
    {
        return Err(AppError::new("assets.bad_month").on_field("firstMonth"));
    }
    let cost = change.cost.unwrap_or(was.cost);
    let salvage = change.salvage.unwrap_or(was.salvage);
    let life = change.life_months.unwrap_or(was.life_months);
    amounts(cost, salvage, life)?;
    let revised = AssetRow {
        acquired_on: acquired_on
            .clone()
            .unwrap_or_else(|| was.acquired_on.clone()),
        first_month: first_month.clone(),
        cost,
        salvage,
        life_months: life,
        ..was.clone()
    };
    let posted = plan::posted_months(handle, &was.id).await?;
    let mut months = plan::plan(&revised, &posted, plan::places(ctx).await?);
    plan::classify(ctx, &revised, &mut months).await?;
    let due: Vec<_> = months
        .iter()
        .filter(|m| plan::due(m))
        .map(|m| format!("fixed_asset:{}:{}", was.id, m.month))
        .collect();
    let reconcile = xlarge_platform::books::RECONCILE_WAITS;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $asset = type::record('fixed_asset', $id);
             LET $changed = (UPDATE $asset SET
                 name = $name ?? name,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 category = IF ($category ?? NONE) = NONE THEN category ELSE type::record('asset_category', $category) END,
                 acquired_on = $acquired_on ?? acquired_on, first_month = $first_month ?? NONE,
                 first_month_chosen = $first_month_chosen,
                 cost = IF ($cost ?? NONE) = NONE THEN cost ELSE <decimal> $cost END,
                 salvage = IF ($salvage ?? NONE) = NONE THEN salvage ELSE <decimal> $salvage END,
                 life_months = $life ?? life_months,
                 version = version + 1
                 WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};
             {reconcile}"
        ))
        .bind("due",due)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", change.version.unwrap_or(was.version))
        .bind("name", tidy(change.name))
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note))
        .bind("category", category)
        .bind("first_month", first_month)
        .bind("first_month_chosen",first_month_chosen)
        .bind("acquired_on", acquired_on)
        .bind("cost", change.cost.map(|cost| cost.to_string()))
        .bind("salvage", change.salvage.map(|salvage| salvage.to_string()))
        .bind("life", change.life_months)
        .run()
        .await?;
    asset(ctx, &was.id).await
}

/// One step from the state it is in, at the version read.
async fn step(ctx: &Ctx, at: At, from: &[&str], to: &str) -> Result<Asset> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    if !live(&was) {
        return Err(AppError::new("assets.final").on_field("state"));
    }
    if !from.contains(&was.state.as_str()) {
        return Err(AppError::new("assets.not_now").on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('fixed_asset', $id) SET state = $to,
                 version = version + 1
                 WHERE version = $version AND state = $from{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("from", &was.state)
        .bind("to", to)
        .run()
        .await?;
    asset(ctx, &was.id).await
}

/// Sent for repair: it goes on depreciating.
pub async fn to_repair(ctx: &Ctx, at: At) -> Result<Asset> {
    step(ctx, at, &["active"], "in_repair").await
}

/// Back from repair, in use again.
pub async fn back(ctx: &Ctx, at: At) -> Result<Asset> {
    step(ctx, at, &["in_repair"], "active").await
}

/// Retired on a day: no month from that month on is depreciated, and whoever
/// held it gives it back that day, in the same transaction.
pub async fn retire(ctx: &Ctx, retiring: Retiring) -> Result<Asset> {
    let handle = ctx.handle();
    let was = row(handle, &retiring.id).await?;
    if was.version != retiring.version {
        return Err(stale(&retiring.id));
    }
    if !live(&was) {
        return Err(AppError::new("assets.final").on_field("state"));
    }
    let day = match tidy(retiring.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    if day < was.acquired_on {
        return Err(AppError::new("assets.retired_before_acquired").on_field("day"));
    }
    let (open, companies) = company::bound(handle);
    let clear_waits = xlarge_platform::books::RETIRE_WAITS;
    handle
        .guarded(format!(
            "LET $asset = type::record('fixed_asset', $id);
             LET $moved = (UPDATE $asset SET state = 'retired', retired_on = $day, holder = NONE,
                 version = version + 1
                 WHERE version = $version AND state IN ['active', 'in_repair']{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             {clear_waits}
             UPDATE asset_custody SET until_day = IF from_day > $day THEN from_day ELSE $day END
                 WHERE asset = $asset AND until_day = NONE;"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", retiring.version)
        .bind("retired_month", &day[..7])
        .bind("day", day)
        .run()
        .await?;
    asset(ctx, &was.id).await
}

/// The asset handed over to a person from a day: the one who held it gives it
/// back that day, and the new custody starts; at the version read, on the
/// asset's own row (the guard).
pub async fn hand_over(ctx: &Ctx, input: HandingOver) -> Result<Asset> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    if !live(&was) {
        return Err(AppError::new("assets.final").on_field("state"));
    }
    if was.version != input.version {
        return Err(stale(&input.id));
    }
    let employee = input
        .employee
        .trim()
        .trim_start_matches("employees:")
        .to_string();
    match xlarge_module_employees::published::card(handle, &employee).await? {
        Some(card) if !card.archived => {}
        Some(_) => return Err(AppError::new("assets.employee_left").on_field("employee")),
        None => {
            return Err(AppError::not_found("assets.no_such_employee")
                .with("employee", &employee)
                .on_field("employee"));
        }
    }
    if was.holder.as_deref() == Some(employee.as_str()) {
        return Err(AppError::new("assets.held_already").on_field("employee"));
    }
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $asset = type::record('fixed_asset', $id);
             LET $moved = (UPDATE $asset SET holder = $employee, version = version + 1
                 WHERE version = $version AND state != 'retired'{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             UPDATE asset_custody SET until_day = $day WHERE asset = $asset AND until_day = NONE;
             CREATE asset_custody SET asset = $asset, employee = $employee, from_day = $day,
                 note = $note ?? NONE, by = type::record('app_user', $me);"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("employee", employee)
        .bind("day", day)
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await?;
    asset(ctx, &was.id).await
}

/// Given back by whoever held it, on a day; in nobody's custody then.
pub async fn take_back(ctx: &Ctx, input: crate::model::Retiring) -> Result<Asset> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    if was.version != input.version {
        return Err(stale(&input.id));
    }
    if was.holder.is_none() {
        return Err(AppError::new("assets.held_by_nobody").on_field("employee"));
    }
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $asset = type::record('fixed_asset', $id);
             LET $moved = (UPDATE $asset SET holder = NONE, version = version + 1
                 WHERE version = $version AND holder != NONE AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             UPDATE asset_custody SET until_day = $day WHERE asset = $asset AND until_day = NONE;"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("day", day)
        .run()
        .await?;
    asset(ctx, &was.id).await
}
