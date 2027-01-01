//! An asset's straight-line plan and its months in the books (spec 114,
//! decisions 3 and 4).
//!
//! The plan is read, never kept: month n's depreciation is (cost − salvage)
//! ÷ life, rounded at the places the workspace's currency has, and the last
//! month takes what is left, so the months add up to the amount exactly. A
//! month in the books keeps the amount it was posted at, and the months still
//! to come share what those left. A month that rounding would leave at zero
//! or below is not in the plan. It runs from the month after the asset was
//! acquired, and none from the month it was retired in. What
//! is kept is each month told to the books, once per asset and month: its row's id is
//! the asset and the month, written in the same transaction as the entry due,
//! so a second run finds it there and writes neither.

use crate::register::STALE;
use chrono::{Datelike, NaiveDate};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::books;
use xlarge_platform::books::CHECK_MONTH;
use xlarge_platform::books::TRACK_WAIT;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{AssetRow, Depreciated, Depreciating, PlanMonth};
use crate::register;

/// `2026-10`, read: its year and month.
pub fn a_month(month: &str) -> Result<(i32, u32)> {
    NaiveDate::parse_from_str(&format!("{}-01", month.trim()), "%Y-%m-%d")
        .map(|day| (day.year(), day.month()))
        .map_err(|_| AppError::new("assets.bad_month").on_field("month"))
}

fn month_after(year: i32, month: u32) -> (i32, u32) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn month_before(year: i32, month: u32) -> (i32, u32) {
    if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

fn label(year: i32, month: u32) -> String {
    format!("{year:04}-{month:02}")
}

/// The last day of a month, which its entry is dated.
pub fn last_day(month: &str) -> Result<String> {
    let (year, month) = a_month(month)?;
    let (next_year, next_month) = month_after(year, month);
    let first = NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .ok_or_else(|| AppError::new("assets.bad_month").on_field("month"))?;
    Ok((first - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string())
}

/// The month just ended, on a day.
pub fn month_ended(today: &str) -> String {
    let (year, month) = a_month(&today[..7.min(today.len())]).unwrap_or((1970, 1));
    let (year, month) = month_before(year, month);
    label(year, month)
}

/// What an ordinary month takes.
enum Ordinary {
    /// The share, rounded. The last month takes what that leaves.
    Share(Decimal),
    /// An even part of what is left, so no month is more than a unit from
    /// another: 1,000 yen over 60 months is 17s and 16s.
    Even,
    /// One unit of the last place, on as many early months as the total
    /// allows; the last of those keeps any fraction.
    Unit,
}

/// How `to_take` is spread over `life` months at `places`.
///
/// The rounded share when that leaves a positive last month, so 12,000 over 36
/// stays 333.33 and then 333.45. When that rounding would pass the total the
/// months are even, and when a month would be under a unit it is one unit.
fn ordinary(to_take: Decimal, life: i64, places: u32) -> Ordinary {
    let unit = Decimal::new(1, places);
    let each = rounded(to_take / Decimal::from(life), places);
    if each > Decimal::ZERO && each * Decimal::from(life - 1) < to_take {
        Ordinary::Share(each)
    } else if each > unit {
        Ordinary::Even
    } else {
        Ordinary::Unit
    }
}

fn rounded(amount: Decimal, places: u32) -> Decimal {
    amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero)
}

/// What each month of the plan takes, by its place after the month the asset
/// was acquired in, from nought: none for a month that takes nothing. They
/// sum to `to_take`.
///
/// `told` is what each month was posted at, where it was. Those amounts stand,
/// whatever places they were rounded at, and the last month not yet posted
/// takes what all the others left.
fn amounts(
    to_take: Decimal,
    life: i64,
    places: u32,
    told: &[Option<Decimal>],
) -> Vec<Option<Decimal>> {
    let life = life.max(1);
    let unit = Decimal::new(1, places);
    let ordinary = ordinary(to_take, life, places);
    let least = match ordinary {
        Ordinary::Unit => unit,
        _ => Decimal::ZERO,
    };
    let life = usize::try_from(life).unwrap_or(1);
    let mut left = to_take - told.iter().flatten().sum::<Decimal>();
    let told = |n: usize| told.get(n).copied().flatten();
    let last = (0..life).rev().find(|n| told(*n).is_none());
    let mut to_come = (0..life).filter(|n| told(*n).is_none()).count();
    (0..life)
        .map(|n| {
            if let Some(amount) = told(n) {
                return Some(amount);
            }
            if left <= Decimal::ZERO {
                return None;
            }
            let each = match ordinary {
                Ordinary::Share(each) => each,
                Ordinary::Even => rounded(left / Decimal::from(to_come), places).max(unit),
                Ordinary::Unit => unit,
            };
            to_come -= 1;
            let after = left - each;
            let amount = if Some(n) == last || after <= Decimal::ZERO || after < least {
                left
            } else {
                each
            };
            left -= amount;
            Some(amount)
        })
        .collect()
}

/// The plan, month by month, at `places`: what each takes off, what it has
/// taken by then and what is left, and which are in the books.
pub fn plan(row: &AssetRow, posted: &[PostedMonth], places: u32) -> Vec<PlanMonth> {
    let Ok((year, month)) = a_month(&row.acquired_on[..7.min(row.acquired_on.len())]) else {
        return Vec::new();
    };
    // The months of its life, and what each was posted at.
    let mut months = Vec::new();
    let mut at = month_after(year, month);
    for _ in 0..row.life_months.max(1) {
        months.push(label(at.0, at.1));
        at = month_after(at.0, at.1);
    }
    let told: Vec<Option<Decimal>> = months
        .iter()
        .map(|month| {
            posted
                .iter()
                .find(|one| one.month == *month)
                .map(|one| one.amount)
        })
        .collect();
    let amounts = amounts(row.cost - row.salvage, row.life_months, places, &told);
    // Retired, no month from the month it was retired in.
    let until = row
        .retired_on
        .as_deref()
        .map(|day| day[..7.min(day.len())].to_string());
    let mut out = Vec::new();
    let mut accumulated = Decimal::ZERO;
    for ((month, amount), told) in months.into_iter().zip(amounts).zip(told) {
        if until
            .as_deref()
            .is_some_and(|until| month.as_str() >= until)
        {
            break;
        }
        let Some(amount) = amount else {
            continue;
        };
        accumulated += amount;
        out.push(PlanMonth {
            posted: told.is_some(),
            carried: told.is_none() && row.first_month.as_ref().is_some_and(|first| month < *first),
            review: false,
            month,
            amount,
            accumulated,
            book_value: row.cost - accumulated,
        });
    }
    out
}

pub(crate) fn due(month: &PlanMonth) -> bool {
    !month.posted && !month.review && !month.carried && month.amount > Decimal::ZERO
}

/// What it is worth today by its plan: its cost less the months ended.
pub fn book_value(row: &AssetRow, posted: &[PostedMonth], places: u32, today: &str) -> Decimal {
    value_at(row, &plan(row, posted, places), today)
}

pub(crate) fn value_at(row: &AssetRow, months: &[PlanMonth], today: &str) -> Decimal {
    let this_month = &today[..7.min(today.len())];
    months
        .iter()
        .rev()
        .find(|month| month.month.as_str() < this_month)
        .map_or(row.cost, |month| month.book_value)
}

/// A month of an asset in the books, and what it was posted at.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, SurrealValue)]
pub struct PostedMonth {
    pub month: String,
    pub amount: Decimal,
}

/// How many places the plan is rounded at: the workspace's own currency's.
pub(crate) async fn places(ctx: &Ctx) -> Result<u32> {
    xlarge_platform::money::base_places(ctx, xlarge_module_currency::published::places_of).await
}

/// The months of an asset in the books.
pub async fn posted_months(handle: &Handle, asset: &str) -> Result<Vec<PostedMonth>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT month, amount FROM asset_depreciation
                 WHERE asset = type::record('fixed_asset', $asset) ORDER BY month",
        )
        .bind(("asset", asset.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The company an asset belongs to, read with the rows the night job posts.
/// The job is open, so the row is the only correct source for the books.
#[derive(Deserialize, SurrealValue)]
struct DueCompany {
    id: String,
    company: String,
}

#[derive(Deserialize, SurrealValue)]
struct Review {
    cutoff: String,
    decision: Option<String>,
}

// The caller has read this asset in the request's companies.
async fn review(handle: &Handle, id: &str) -> Result<Option<Review>> {
    let (open, companies) = company::bound(handle);
    // The table is private. Keep the reader's company predicate on the server connection.
    let mut response = handle
        .conn()
        .query(
            "SELECT cutoff, decision FROM type::record('asset_review', $id)
             WHERE asset = type::record('fixed_asset', $id)
               AND ($xl_open OR record::id(asset.company ?? type::record('company', 'the')) IN $xl_companies)",
        )
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.to_owned()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub(crate) async fn classify(ctx: &Ctx, row: &AssetRow, months: &mut [PlanMonth]) -> Result<usize> {
    if row.first_month.is_none()
        || (months.iter().any(|m| m.posted) && months.iter().any(|m| m.carried))
    {
        let review = review(ctx.handle(), &row.id).await?;
        let fallback = month_ended(&register::today(ctx));
        let cutoff = row
            .first_month
            .as_ref()
            .or_else(|| review.as_ref().map(|r| &r.cutoff))
            .unwrap_or(&fallback);
        let decision = review.as_ref().and_then(|r| r.decision.as_deref());
        for m in months.iter_mut().filter(|m| !m.posted && m.month < *cutoff) {
            m.review = decision.is_none();
            m.carried = decision == Some("carried");
        }
    }
    Ok(months.iter().filter(|m| m.review).count())
}

async fn start_review(ctx: &Ctx, row: &AssetRow) -> Result<()> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $asset = type::record('fixed_asset', $id);
        IF !record::exists(type::record('asset_review',$id)) AND array::len(SELECT VALUE id FROM $asset WHERE version=$version AND {READ_IN}) > 0 {{
            CREATE type::record('asset_review',$id) SET asset=$asset, cutoff=$cutoff;
        }};"
        ))
        .bind("id",&row.id)
        .bind("version",row.version)
        .bind("cutoff",row.first_month.clone().unwrap_or_else(||month_ended(&register::today(ctx))))
        .bind("xl_open",open)
        .bind("xl_companies",companies)
        .run().await?;
    Ok(())
}

/// Decide exactly once. A post decision survives a closed month or an
/// interrupted run, so the next night picks up only the outstanding months.
pub async fn decide(ctx: &Ctx, at: crate::model::At, post: bool) -> Result<Depreciated> {
    let handle = ctx.handle();
    let row = register::row(handle, &at.id).await?;
    if row.version != at.version
        || (row.first_month.is_some() && !register::asset(ctx, &row.id).await?.needs_review)
    {
        return Err(AppError::new("assets.stale").on_field("version"));
    }
    start_review(ctx, &row).await?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $allowed = (SELECT VALUE id FROM type::record('fixed_asset',$id) WHERE version=$version AND {READ_IN});
        LET $changed=(UPDATE type::record('asset_review',$id) SET decision=$decision WHERE decision=NONE AND asset IN $allowed RETURN VALUE id);
        IF array::len($changed)=0 {{ THROW '{STALE}' }};"
        ))
        .bind("id",&row.id).bind("version",at.version).bind("decision",if post {"post"} else {"carried"}).bind("xl_open",open).bind("xl_companies",companies).run().await?;
    if !post {
        return Ok(Depreciated {
            month: month_ended(&register::today(ctx)),
            waiting: vec![],
            posted: 0,
            already: 0,
            amount: Decimal::ZERO,
        });
    }
    run(ctx, Depreciating::default(), Some(&row.id)).await
}

/// Post the requested month, or catch up every ended month on the nightly run.
pub async fn depreciate(ctx: &Ctx, asked: Depreciating) -> Result<Depreciated> {
    run(ctx, asked, None).await
}

async fn run(ctx: &Ctx, asked: Depreciating, only: Option<&str>) -> Result<Depreciated> {
    let handle = ctx.handle();
    let month = match asked
        .month
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        Some(month) => {
            let (year, number) = a_month(month)?;
            label(year, number)
        }
        None => month_ended(&register::today(ctx)),
    };
    if month.as_str() >= &register::today(ctx)[..7] {
        return Err(AppError::new("assets.month_not_ended").on_field("month"));
    }
    let catch_up = asked.month.as_deref().is_none_or(|m| m.trim().is_empty());
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id,
                    record::id(company ?? type::record('company', 'the')) AS company
                 FROM fixed_asset WHERE (($only ?? NONE) = NONE OR record::id(id) = $only) AND acquired_on < $first AND {READ_IN} ORDER BY code"
        ))
        .bind(("only",only.map(str::to_owned)))
        .bind(("first", format!("{month}-01")))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<DueCompany> = found.take(0).map_err(AppError::from)?;
    let mut done = Depreciated {
        waiting: Vec::new(),
        month: month.clone(),
        posted: 0,
        already: 0,
        amount: Decimal::ZERO,
    };
    let entry = books::statement();
    let places = places(ctx).await?;
    for item in rows {
        let row = register::row(handle, &item.id).await?;
        let posted = posted_months(handle, &row.id).await?;
        if catch_up && row.first_month.is_none() && review(handle, &row.id).await?.is_none() {
            start_review(ctx, &row).await?;
        }
        let mut months = plan(&row, &posted, places);
        classify(ctx, &row, &mut months).await?;
        for this in months
            .into_iter()
            .filter(|one| one.month == month || (catch_up && one.month < month))
        {
            if this.posted {
                done.already += 1;
                continue;
            }
            if !due(&this) {
                continue;
            }
            let month = this.month;
            let day = last_day(&month)?;
            let written = handle
                .guarded(format!(
                    "LET $key = string::concat($asset, '_', $month);
                 IF record::exists(type::record('asset_depreciation', $key)) {{
                     THROW '{{\"code\":\"assets.posted_already\",\"field\":\"month\"}}'
                 }};
                 LET $current = (SELECT VALUE version FROM type::record('fixed_asset',$asset)
                    WHERE (company ?? company:the) = type::record('company',$books_company) AND {READ_IN})[0];
                 IF $current != $version {{ THROW '{{\"code\":\"assets.stale\",\"field\":\"version\"}}' }};
                 {CHECK_MONTH}
                 {TRACK_WAIT}
                 IF !$month_closed {{
                     CREATE type::record('asset_depreciation', $key) SET
                         asset = type::record('fixed_asset', $asset), month = $month,
                         amount = <decimal> $books_amount;
                     {entry};
                 }};
                 RETURN $month_closed;"
                ))
                .bind("asset", &row.id)
                .bind("version", row.version)
                .bind("xl_open",open)
                .bind("xl_companies",company::bound(handle).1)
                .bind("month", &month)
                .bind("books_document", format!("fixed_asset:{}:{month}", row.id))
                .bind("books_kind", books::kind::ASSET_DEPRECIATION)
                .bind("books_day", &day)
                .bind("books_reference", &row.code)
                .bind("books_partner", None::<String>)
                .bind("books_amount", this.amount.to_string())
                .bind("books_account", &row.expense_account)
                .bind("books_contra", &row.depreciation_account)
                .bind("books_company", &item.company)
                .run()
                .await;
            match written {
                Ok(mut result) => {
                    if result.answer::<Option<bool>>()? == Some(true) {
                        done.waiting.push(crate::model::Waiting {
                            id: row.id.clone(),
                            code: row.code.clone(),
                            month,
                            reason: "assets.month_closed".into(),
                        });
                    } else {
                        done.posted += 1;
                        done.amount += this.amount;
                    }
                }
                // Another run wrote it first.
                Err(err) if err.code == "assets.posted_already" => done.already += 1,
                Err(err) => return Err(err),
            }
        }
    }
    tracing::info!(
        month,
        posted = done.posted,
        already = done.already,
        "depreciation was told to the books"
    );
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn an_asset(
        cost: &str,
        salvage: &str,
        life: i64,
        acquired: &str,
        retired: Option<&str>,
    ) -> AssetRow {
        AssetRow {
            id: "a".into(),
            code: "A-1".into(),
            name: "A".into(),
            category: "other".into(),
            category_name: "assets.category.other".into(),
            expense_account: "770".into(),
            depreciation_account: "257".into(),
            acquired_on: acquired.into(),
            first_month: None,
            first_month_chosen: None,
            cost: Decimal::from_str_exact(cost).expect("a cost"),
            salvage: Decimal::from_str_exact(salvage).expect("a salvage"),
            life_months: life,
            state: if retired.is_some() {
                "retired"
            } else {
                "active"
            }
            .into(),
            retired_on: retired.map(str::to_string),
            holder: None,
            note: None,
            created_at: chrono::Utc::now(),
            version: 1,
        }
    }

    #[test]
    fn the_plan_adds_up_to_the_cent_and_starts_the_month_after() {
        let months = plan(&an_asset("12000.00", "0", 36, "2026-01-15", None), &[], 2);
        assert_eq!(months.len(), 36);
        assert_eq!(months[0].month, "2026-02");
        assert_eq!(months[0].amount, Decimal::new(33333, 2));
        assert_eq!(months[34].amount, Decimal::new(33333, 2));
        assert_eq!(months[35].month, "2029-01");
        assert_eq!(months[35].amount, Decimal::new(33345, 2));
        let sum: Decimal = months.iter().map(|month| month.amount).sum();
        assert_eq!(sum, Decimal::new(1_200_000, 2));
        assert_eq!(months[35].book_value, Decimal::ZERO);
        // With a salvage, what is left at the end is the salvage.
        let months = plan(&an_asset("1000", "100", 12, "2026-12-01", None), &[], 2);
        assert_eq!(months[0].month, "2027-01");
        assert_eq!(months[11].book_value, Decimal::from(100));
        // Retired in a month, none from that month.
        let months = plan(
            &an_asset("1200", "0", 12, "2026-01-10", Some("2026-05-20")),
            &[],
            2,
        );
        assert_eq!(
            months.iter().map(|m| m.month.as_str()).collect::<Vec<_>>(),
            ["2026-02", "2026-03", "2026-04"]
        );
    }

    #[test]
    fn a_small_cost_over_a_long_life_stays_above_zero_and_still_adds_up() {
        let small = plan(&an_asset("0.20", "0", 36, "2026-01-15", None), &[], 2);
        assert!(small.iter().all(|month| month.amount > Decimal::ZERO));
        let sum: Decimal = small.iter().map(|month| month.amount).sum();
        assert_eq!(sum, Decimal::new(20, 2));
        assert_eq!(small.last().expect("a month").book_value, Decimal::ZERO);
        let one = plan(&an_asset("1", "0", 120, "2026-01-15", None), &[], 2);
        assert!(one.iter().all(|month| month.amount > Decimal::ZERO));
        let sum: Decimal = one.iter().map(|month| month.amount).sum();
        assert_eq!(sum, Decimal::ONE);
        // The acceptance case stays exact: 333.33, then 333.45.
        let kept = plan(&an_asset("12000.00", "0", 36, "2026-01-15", None), &[], 2);
        assert_eq!(kept.len(), 36);
        assert_eq!(kept[0].amount, Decimal::new(33333, 2));
        assert_eq!(kept[35].amount, Decimal::new(33345, 2));
    }

    fn told(months: &[(&str, &str)]) -> Vec<PostedMonth> {
        months
            .iter()
            .map(|(month, amount)| PostedMonth {
                month: (*month).into(),
                amount: Decimal::from_str_exact(amount).expect("an amount"),
            })
            .collect()
    }

    fn taken(months: &[PlanMonth]) -> Vec<String> {
        months.iter().map(|one| one.amount.to_string()).collect()
    }

    /// Yen, lira and dinars: the same 1000 over three months.
    #[test]
    fn the_plan_is_rounded_at_the_places_it_is_given() {
        let row = an_asset("1000", "0", 3, "2026-01-15", None);
        for (places, expected) in [
            (0, ["333", "333", "334"]),
            (2, ["333.33", "333.33", "333.34"]),
            (3, ["333.333", "333.333", "333.334"]),
        ] {
            assert_eq!(taken(&plan(&row, &[], places)), expected, "{places}");
        }
    }

    /// 1,000 yen over 60 months is 16.67 a month. Whole yen come to 17s and
    /// 16s, never 16 for five years and 56 in the last month.
    #[test]
    fn whole_yen_are_spread_evenly_and_still_add_up() {
        let row = an_asset("1000", "0", 60, "2026-01-15", None);
        let fresh = plan(&row, &[], 0);
        assert_eq!(fresh.len(), 60);
        assert!(
            fresh
                .iter()
                .all(|one| [Decimal::from(16), Decimal::from(17)].contains(&one.amount)),
            "{:?}",
            taken(&fresh)
        );
        assert_eq!(fresh[59].accumulated, Decimal::from(1000));
        assert_eq!(fresh[59].book_value, Decimal::ZERO);
        for count in 0..=fresh.len() {
            let posted: Vec<PostedMonth> = fresh[..count]
                .iter()
                .map(|one| PostedMonth {
                    month: one.month.clone(),
                    amount: one.amount,
                })
                .collect();
            assert_eq!(taken(&plan(&row, &posted, 0)), taken(&fresh), "{count}");
        }
    }

    /// Ten yen over three years was posted at hundredths, for more months
    /// than ten whole yen fill. What was posted stands, the months to come
    /// are whole, and the plan still comes to ten.
    #[test]
    fn months_posted_at_other_places_stand_and_the_rest_adds_up() {
        let row = an_asset("10", "0", 36, "2026-01-15", None);
        let months: Vec<String> = (2..=12)
            .map(|month| format!("2026-{month:02}"))
            .chain(["2027-01".to_string(), "2027-02".to_string()])
            .collect();
        let posted: Vec<(&str, &str)> = months
            .iter()
            .map(|month| (month.as_str(), "0.28"))
            .collect();
        let found = plan(&row, &told(&posted), 0);
        assert!(found[..13].iter().all(|one| one.posted));
        assert_eq!(
            taken(&found[13..]),
            ["1", "1", "1", "1", "1", "1.36"],
            "{found:?}"
        );
        assert_eq!(
            found.last().expect("a month").accumulated,
            Decimal::from(10)
        );
        // The last month of the life posted already: an earlier one not yet
        // posted takes what is left.
        let row = an_asset("1000", "0", 3, "2026-01-15", None);
        let found = plan(
            &row,
            &told(&[("2026-02", "333.33"), ("2026-04", "333.34")]),
            0,
        );
        assert_eq!(taken(&found), ["333.33", "333.33", "333.34"]);
        assert_eq!(found[2].book_value, Decimal::ZERO);
    }

    /// A lira plan is the one it was, however many of its months are posted.
    #[test]
    fn a_lira_plan_does_not_move_as_its_months_are_posted() {
        for (cost, life) in [("12000.00", 36), ("0.20", 36), ("1", 120), ("99.99", 7)] {
            let row = an_asset(cost, "0", life, "2026-01-15", None);
            let fresh = plan(&row, &[], 2);
            for count in 0..=fresh.len() {
                let posted: Vec<PostedMonth> = fresh[..count]
                    .iter()
                    .map(|one| PostedMonth {
                        month: one.month.clone(),
                        amount: one.amount,
                    })
                    .collect();
                assert_eq!(
                    taken(&plan(&row, &posted, 2)),
                    taken(&fresh),
                    "{cost} {count}"
                );
            }
        }
    }

    #[test]
    fn a_month_ended_and_its_last_day() {
        assert_eq!(month_ended("2026-01-03"), "2025-12");
        assert_eq!(month_ended("2026-10-14"), "2026-09");
        assert_eq!(last_day("2028-02").expect("a day"), "2028-02-29");
        assert_eq!(last_day("2026-12").expect("a day"), "2026-12-31");
    }
}
