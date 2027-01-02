//! Period budgets: a header names its days and what exceeding it does, a line
//! names the account — and the cost centre, where one is watched — and the
//! amount. The actuals are never stored: they are read from the journal when
//! asked, the way the statements read it, and an entry a blocking budget
//! would pass is refused by the journal's own event (schema version 33).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{self, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::ledger::{self, MOVED};

/// A budget's header, as it crosses the wire.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub id: String,
    pub name: String,
    /// `2026-01-01`, the first day it watches.
    pub first_day: String,
    /// `2026-12-31`, the last day it watches.
    pub last_day: String,
    /// `warn` shows the overrun on the budgets screen; `block` refuses the entry.
    pub action: String,
    pub archived: bool,
    pub version: i64,
}

/// A budget to write.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBudget {
    pub name: String,
    pub first_day: String,
    pub last_day: String,
    pub action: String,
}

/// What a header's change may name; a field left out stays as it was.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BudgetChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub first_day: Option<String>,
    #[serde(default)]
    pub last_day: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
}

/// One budget line with the actuals read against it, as the list answers it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub id: String,
    pub budget: String,
    pub budget_name: String,
    /// The header's answer: `warn` or `block`.
    pub budget_action: String,
    pub first_day: String,
    pub last_day: String,
    /// The chart account, by id, and its code the table shows.
    pub account: String,
    pub account_code: String,
    /// The cost centre, by id, where the line names one.
    pub analytic: Option<String>,
    pub analytic_code: Option<String>,
    pub amount: Decimal,
    pub version: i64,
    /// What the journal holds against the line over its days.
    pub actual: Decimal,
    /// The amount left; negative where the budget is passed.
    pub remaining: Decimal,
    /// The actuals passed the amount.
    pub over: bool,
}

/// A budget line to write: the budget, the account, maybe the cost centre,
/// and the amount for the period.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLine {
    pub budget: String,
    pub account: String,
    #[serde(default)]
    pub analytic: Option<String>,
    pub amount: Decimal,
}

/// What a line's change may name.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LineChange {
    pub id: String,
    pub version: i64,
    pub amount: Decimal,
}

/// `{id, version}`: what an archive or a restore is asked of.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    /// `all` shows archived budgets' lines too.
    #[serde(default)]
    pub show: Option<String>,
}

const ACTIONS: [&str; 2] = ["warn", "block"];

fn an_action(text: &str) -> Result<String> {
    let action = text.trim().to_ascii_lowercase();
    if !ACTIONS.contains(&action.as_str()) {
        return Err(AppError::new("accounting.bad_action").on_field("action"));
    }
    Ok(action)
}

/// One header, what every write reads first and what a write answers.
pub async fn one(handle: &Handle, id: &str) -> Result<Budget> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, first_day, last_day, action, archived, version
             FROM type::record('budget', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Budget> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("accounting.no_such_budget").on_field("id"))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredLine {
    id: String,
    budget: String,
    budget_name: String,
    /// The folded name the list orders by: SurrealDB sorts only by what the
    /// projection holds, so a path such as `budget.name_key` left out of it
    /// would leave the rows in the order they happen to be read.
    #[allow(dead_code)]
    budget_key: String,
    budget_action: String,
    first_day: String,
    last_day: String,
    account: String,
    account_code: String,
    account_kind: String,
    analytic: Option<String>,
    analytic_code: Option<String>,
    amount: Decimal,
    version: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Bit {
    account: String,
    kurus: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct FlatLine {
    account: String,
    debit: Decimal,
    credit: Decimal,
    analytic: Vec<Bit>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct EntryLines {
    day: String,
    year_end: Option<String>,
    reversal: bool,
    lines: Vec<FlatLine>,
}
fn is_credit_normal(kind: &str) -> bool {
    kind == "income" || kind == "liability" || kind == "equity"
}

/// Usage counts a credit-normal account's balance the other way up, so a
/// budget on an income account reads what came in over what went back.
fn signed(kind: &str, debit: Decimal, credit: Decimal) -> Decimal {
    if is_credit_normal(kind) {
        credit - debit
    } else {
        debit - credit
    }
}

/// The actuals of one stored line, read from the journal the way the block
/// event reads them: VUK rows over the line's days, portions as whole minor
/// units at the currency's `places`, nothing stored beside the line.
fn usage(line: &StoredLine, flat: &[EntryLines], places: u32) -> Decimal {
    let sign = if is_credit_normal(&line.account_kind) {
        -Decimal::ONE
    } else {
        Decimal::ONE
    };
    let own = flat
        .iter()
        .filter(|entry| entry.day >= line.first_day && entry.day <= line.last_day)
        // Only balance sheet accounts carry forward. An expense labelled
        // opening is still a charge against a blocking budget.
        .filter(|entry| {
            entry.year_end.as_deref() != Some("opening")
                || matches!(line.account_kind.as_str(), "income" | "expense")
        })
        .flat_map(|entry| {
            entry.lines.iter().filter(move |item| {
                item.account == line.account
                    && if line.budget_action == "block" {
                        // Limit consumption matches the schema guard even for
                        // a charge someone marked as a closing or carry.
                        entry.year_end.is_none()
                            || (sign * (item.debit - item.credit) > Decimal::ZERO) != entry.reversal
                    } else {
                        crate::model::counts_in_balance(entry.year_end.as_deref())
                    }
            })
        });
    match &line.analytic {
        Some(cost_centre) => {
            let kurus: i64 = own
                .flat_map(|entry| entry.analytic.iter())
                .filter(|bit| &bit.account == cost_centre)
                .map(|bit| bit.kurus)
                .sum();
            sign * Decimal::new(kurus, places)
        }
        None => {
            let (debit, credit) = own
                .fold((Decimal::ZERO, Decimal::ZERO), |(debit, credit), entry| {
                    (debit + entry.debit, credit + entry.credit)
                });
            signed(&line.account_kind, debit, credit)
        }
    }
}

/// The places of the workspace's currency, which a portion is stored at.
async fn places(ctx: &Ctx) -> Result<u32> {
    xlarge_platform::money::base_places(ctx, xlarge_module_currency::published::places_of).await
}

/// Put the currency's places on the lines written before a line kept them.
/// The posting run calls this before it writes portions, and nothing else
/// writes new ones. A currency of two places changes no line.
pub async fn keep_places(ctx: &Ctx) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE budget_line SET places = $places, version = version + 1
             WHERE (places ?? 2) != $places;",
        )
        .bind("places", places(ctx).await?)
        .run()
        .await?;
    Ok(())
}

/// Every budget line with its actuals against the amount, the budgets
/// screen's rows. Budgets are a handful a workspace keeps by hand, so the
/// list is read whole and paged in memory, by budget name, then account code
/// and cost centre. The search box asks by the budget's name, the way every
/// list answers what was typed into it.
pub async fn list(ctx: &Ctx, page: Page, filter: Filter) -> Result<Listing<Line>> {
    let handle = ctx.handle();
    let search = if page.searched().is_some() {
        " AND fn::fold_key(budget.name) CONTAINS fn::fold_key($query)"
    } else {
        ""
    };
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(budget) AS budget, budget.name AS budget_name,
                    budget.action AS budget_action, budget.first_day AS first_day,
                    budget.last_day AS last_day, record::id(account) AS account,
                    account.code AS account_code, account.kind AS account_kind,
                    IF analytic = NONE THEN NONE ELSE record::id(analytic) END AS analytic,
                    analytic.code AS analytic_code,
                    budget.name_key AS budget_key, amount, version
             FROM budget_line
             WHERE ($all OR budget.archived = false){search}
             ORDER BY budget_key, account_code, analytic_code"
        ))
        .bind(("all", tidy(filter.show).as_deref() == Some("all")))
        .bind(("query", page.searched().map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<StoredLine> = response.take(0).map_err(AppError::from)?;
    let from = rows.iter().map(|row| row.first_day.as_str()).min();
    let to = rows.iter().map(|row| row.last_day.as_str()).max();
    let flat = match (from, to) {
        (Some(from), Some(to)) => {
            let (open, companies) = company::bound(handle);
            let mut response = handle
                .company_read()
                .conn()
                .query(format!(
                    "SELECT day, year_end, reverses != NONE AS reversal,
                     array::map(lines, |$l| {{
                         account: record::id($l.account), debit: $l.debit, credit: $l.credit,
                         analytic: $l.analytic ?? []
                     }}) AS lines
                     FROM journal_entry
                     WHERE (ledger ?? 'VUK') = 'VUK' AND day >= $from AND day <= $to{READ_AND}"
                ))
                .bind(("from", from.to_string()))
                .bind(("to", to.to_string()))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies))
                .await
                .map_err(AppError::from)?;
            response
                .take::<Vec<EntryLines>>(0)
                .map_err(AppError::from)?
        }
        _ => Vec::new(),
    };
    let places = places(ctx).await?;
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows.drain(..) {
        let actual = usage(&row, &flat, places);
        let remaining = row.amount - actual;
        lines.push(Line {
            id: row.id,
            budget: row.budget,
            budget_name: row.budget_name,
            budget_action: row.budget_action,
            first_day: row.first_day,
            last_day: row.last_day,
            account: row.account,
            account_code: row.account_code,
            analytic: row.analytic,
            analytic_code: row.analytic_code,
            amount: row.amount,
            version: row.version,
            actual,
            remaining,
            over: actual > row.amount,
        });
    }
    Ok(Listing::of_all(lines, &page))
}

/// The screen's read: the lines with their actuals, paged.
pub async fn answer(ctx: &Ctx, input: serde_json::Value) -> Result<serde_json::Value> {
    let page: Page = xlarge_platform::wire::read(input.clone())?;
    let filter: Filter = xlarge_platform::wire::read(input)?;
    page::answer(list(ctx, page, filter).await?).await
}

/// A new budget: its name, its days and what exceeding it does.
pub async fn add(ctx: &Ctx, input: NewBudget) -> Result<Budget> {
    let handle = ctx.handle();
    let name =
        tidy(Some(input.name)).ok_or_else(|| AppError::new("field.required").on_field("name"))?;
    let first_day = ledger::a_day(&input.first_day, "firstDay")?;
    let last_day = ledger::a_day(&input.last_day, "lastDay")?;
    let action = an_action(&input.action)?;
    if first_day > last_day {
        return Err(AppError::new("accounting.days_backwards").on_field("firstDay"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('budget', $id) SET name = $name, first_day = $first_day,
                 last_day = $last_day, action = $action;",
        )
        .bind("id", id.clone())
        .bind("name", name)
        .bind("first_day", first_day)
        .bind("last_day", last_day)
        .bind("action", action)
        .run()
        .await
        .map_err(|err| match err.params.get("index").map(String::as_str) {
            Some("budget_name") => AppError::conflict("accounting.budget_exists").on_field("name"),
            _ => err,
        })?;
    one(handle, &id).await
}

/// A header changed: only the fields the caller named are written.
pub async fn update(ctx: &Ctx, change: BudgetChange) -> Result<Budget> {
    let handle = ctx.handle();
    let found = one(handle, &change.id).await?;
    let name = tidy(change.name);
    let first_day = change
        .first_day
        .as_deref()
        .map(|day| ledger::a_day(day, "firstDay"))
        .transpose()?;
    let last_day = change
        .last_day
        .as_deref()
        .map(|day| ledger::a_day(day, "lastDay"))
        .transpose()?;
    let action = change.action.as_deref().map(an_action).transpose()?;
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('budget', $id) SET
                 name = $name ?? name, first_day = $first_day ?? first_day,
                 last_day = $last_day ?? last_day, action = $action ?? action,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{MOVED}' }};"
        ))
        .bind("id", found.id.clone())
        .bind("name", name)
        .bind("first_day", first_day)
        .bind("last_day", last_day)
        .bind("action", action)
        .bind("version", change.version)
        .run()
        .await?;
    one(handle, &found.id).await
}

/// Put a budget away: out of every list, and its lines stop watching.
pub async fn archive(ctx: &Ctx, at: &At) -> Result<Budget> {
    set_archived(ctx, at, true).await
}

/// The way back. An archive nobody can undo is a delete with extra steps.
pub async fn restore(ctx: &Ctx, at: &At) -> Result<Budget> {
    set_archived(ctx, at, false).await
}

async fn set_archived(ctx: &Ctx, at: &At, archived: bool) -> Result<Budget> {
    let handle = ctx.handle();
    let found = one(handle, &at.id).await?;
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('budget', $id) SET
                 archived = $archived, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{MOVED}' }};"
        ))
        .bind("id", found.id.clone())
        .bind("archived", archived)
        .bind("version", at.version)
        .run()
        .await?;
    one(handle, &found.id).await
}

/// A new line on a budget: the account, maybe the cost centre, the amount.
/// The account and the cost centre are the ids a picker stores; a line on an
/// archived budget is refused, because its watch has ended.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<Line> {
    let handle = ctx.handle();
    let budget = one(handle, &input.budget).await?;
    if budget.archived {
        return Err(AppError::new("accounting.budget_archived").on_field("budget"));
    }
    if input.amount <= Decimal::ZERO {
        return Err(AppError::new("accounting.amount_below_zero").on_field("amount"));
    }
    let account = input.account.trim().to_string();
    let exists: Option<bool> = {
        let mut response = handle
            .conn()
            .query("SELECT VALUE archived FROM type::record('account', $id)")
            .bind(("id", account.clone()))
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)?
    };
    match exists {
        Some(false) => {}
        Some(true) => {
            return Err(AppError::new("accounting.account_archived").on_field("account"));
        }
        None => return Err(AppError::not_found("accounting.no_such_account").on_field("account")),
    }
    let analytic = match input.analytic {
        Some(text) => {
            let text = text.trim().to_string();
            let exists: Option<String> = {
                let mut response = handle
                    .conn()
                    .query("SELECT VALUE record::id(id) FROM type::record('analytic_account', $id)")
                    .bind(("id", text.clone()))
                    .await
                    .map_err(AppError::from)?;
                response.take(0).map_err(AppError::from)?
            };
            match exists {
                Some(_) => Some(text),
                None => {
                    return Err(
                        AppError::not_found("accounting.no_such_analytic").on_field("analytic")
                    );
                }
            }
        }
        None => None,
    };
    let taken: Option<String> = {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM budget_line
                 WHERE budget = type::record('budget', $budget) AND account = type::record('account', $account)
                   AND (IF analytic = NONE THEN 'none' ELSE record::id(analytic) END) = ($given ?? 'none')
                 ORDER BY id LIMIT 1",
            )
            .bind(("budget", budget.id.clone()))
            .bind(("account", account.clone()))
            .bind(("given", analytic.clone()))
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)?
    };
    if taken.is_some() {
        return Err(AppError::conflict("accounting.budget_line_exists").on_field("account"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('budget_line', $id) SET
                 budget = type::record('budget', $budget),
                 account = type::record('account', $account),
                 analytic = IF ($analytic ?? NONE) = NONE THEN NONE
                     ELSE type::record('analytic_account', $analytic) END,
                 amount = type::decimal($amount), places = $places;",
        )
        .bind("places", places(ctx).await?)
        .bind("id", id.clone())
        .bind("budget", budget.id.clone())
        .bind("account", account)
        .bind("analytic", analytic)
        .bind("amount", input.amount.to_string())
        .run()
        .await
        .map_err(|err| match err.params.get("index").map(String::as_str) {
            Some("budget_line_once") => {
                AppError::conflict("accounting.budget_line_exists").on_field("account")
            }
            _ => err,
        })?;
    let listing = list(ctx, Page::default(), Filter::default()).await?;
    listing
        .rows
        .into_iter()
        .find(|line| line.id == id)
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

/// A line's amount changed.
pub async fn update_line(ctx: &Ctx, change: LineChange) -> Result<Line> {
    let handle = ctx.handle();
    if change.amount <= Decimal::ZERO {
        return Err(AppError::new("accounting.amount_below_zero").on_field("amount"));
    }
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('budget_line', $id) SET
                 amount = type::decimal($amount), version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{MOVED}' }};"
        ))
        .bind("id", change.id.clone())
        .bind("amount", change.amount.to_string())
        .bind("version", change.version)
        .run()
        .await?;
    let listing = list(ctx, Page::default(), Filter::default()).await?;
    listing
        .rows
        .into_iter()
        .find(|line| line.id == change.id)
        .ok_or_else(|| AppError::not_found("accounting.no_such_budget_line").on_field("id"))
}

#[cfg(test)]
mod tests {
    use super::{is_credit_normal, signed};
    use rust_decimal::Decimal;

    #[test]
    fn credit_normal_kinds_read_the_other_way_up() {
        assert!(is_credit_normal("income"));
        assert!(is_credit_normal("liability"));
        assert!(is_credit_normal("equity"));
        assert!(!is_credit_normal("asset"));
        assert!(!is_credit_normal("expense"));
        assert_eq!(
            signed("expense", Decimal::new(120, 2), Decimal::ZERO),
            Decimal::new(120, 2)
        );
        assert_eq!(
            signed("income", Decimal::ZERO, Decimal::new(120, 2)),
            Decimal::new(120, 2)
        );
    }
}
