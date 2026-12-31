//! Activity plans and recurring plans (spec 196).
//!
//! An activity plan is a named list of steps. A step says what kind of
//! activity, the words on it, how many days after the plan is applied it is
//! due, and who is given it: the lead's salesperson, or one person the step
//! names. Applying a plan writes every step on a lead in one transaction.
//!
//! A recurring plan is monthly, yearly or a number of months the owner names.
//! A deal keeps one plan and the amount one period of it comes to, in whole
//! minor currency units. Its monthly figure is that amount over the plan's months, and the
//! monthly recurring revenue of won deals keeps adding that figure. The
//! deal's own amount is a separate figure and is never divided into this.

use chrono::Days;
use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{read, tidy};

use crate::deals;
use crate::depth;
use crate::model::ById;
use crate::pipeline;

const KINDS: [&str; 5] = ["call", "meeting", "email", "note", "todo"];
const ASSIGNEES: [&str; 2] = ["salesperson", "person"];

/// The three plans every workspace starts with: monthly, yearly and over three years. The
/// names are dictionary codes, read in the reader's language.
pub const SOWN_PLANS: [(&str, i64, i64); 3] = [
    ("crm.plan.monthly", 1, 1),
    ("crm.plan.yearly", 12, 2),
    ("crm.plan.three_years", 36, 3),
];

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PlanRow {
    pub id: String,
    pub name: String,
    pub steps: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StepRow {
    pub id: String,
    pub plan: String,
    pub kind: String,
    pub summary: String,
    pub days_after: i64,
    pub assignee: String,
    pub person: Option<String>,
    pub sequence: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    #[serde(flatten)]
    pub row: PlanRow,
    #[serde(rename = "items")]
    pub steps: Vec<StepRow>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPlan {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewStep {
    /// The plan, by id. On a plan's own screen it arrives as `id`.
    #[serde(default)]
    pub plan: String,
    #[serde(default)]
    pub id: Option<String>,
    pub kind: String,
    pub summary: String,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub days_after: Option<i64>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub person: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Apply {
    /// The plan, by id. On a plan's own screen it arrives as `id`.
    #[serde(default)]
    pub plan: String,
    #[serde(default)]
    pub id: Option<String>,
    pub lead: String,
    /// The workspace day the plan is applied on. Today when nobody says.
    #[serde(default)]
    pub on: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub plan: String,
    pub lead: String,
    pub on: String,
    pub made: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RecurringPlan {
    pub id: String,
    pub name: String,
    pub months: i64,
    pub position: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRecurringPlan {
    pub name: String,
    pub months: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecurringDraft {
    pub id: String,
    pub version: i64,
    /// The plan, by id. None clears the plan and the amount.
    #[serde(default)]
    pub plan: Option<String>,
    /// What one period of the plan comes to. None clears it.
    #[serde(default)]
    pub amount: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Recurring {
    pub id: String,
    pub version: i64,
    pub monthly_kurus: Option<i64>,
    pub recurring_plan: Option<String>,
    pub recurring_plan_name: Option<String>,
    pub recurring_kurus: Option<i64>,
    /// The plan and the amount as the form named them, so a screen that saves
    /// one field reads the same field back.
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub amount: Option<String>,
}

fn plan_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::new("crm.plan_name").on_field("name"));
    }
    Ok(name.to_string())
}

fn due_days(given: Option<i64>) -> i64 {
    given.unwrap_or(0).clamp(0, 3650)
}

/// The three sown plans, each only where its name is not there yet.
pub async fn sow(handle: &Handle) -> Result<usize> {
    let company = company::write_company(handle, None)?;
    let mut made = 0;
    for (name, months, position) in SOWN_PLANS {
        let mut response = handle
            .company_read()
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM crm_recurring_plan
                 WHERE name = $name AND company_ref = type::record('company', $company) LIMIT 1",
            )
            .bind(("name", name.to_string()))
            .bind(("company", company.clone()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = response.take(0).map_err(AppError::from)?;
        if found.is_empty() {
            handle
                .guarded(
                    "CREATE crm_recurring_plan SET company_ref = type::record('company', $company),
                         name = $name, months = <int>$months,
                         position = <int>$position;",
                )
                .bind("company", company.clone())
                .bind("name", name.to_string())
                .bind("months", months)
                .bind("position", position)
                .run()
                .await?;
            made += 1;
        }
    }
    Ok(made)
}

/// Bring the recurring plans to a workspace that already carried this module.
/// A deal's monthly figure from before the plans stays where it is; nothing
/// is rewritten. A second run changes nothing.
pub async fn carry(handle: &Handle) -> Result<()> {
    sow(handle).await?;
    Ok(())
}

pub async fn recurring_plans(handle: &Handle) -> Result<Vec<RecurringPlan>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name, months, position, version
             FROM crm_recurring_plan WHERE archived = false AND {READ_IN_REF}
             ORDER BY position ASC, name ASC"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_recurring_plan(handle: &Handle, input: NewRecurringPlan) -> Result<RecurringPlan> {
    let name = plan_name(&input.name)?;
    if !(0..=1200).contains(&input.months) {
        return Err(AppError::new("crm.bad_months").on_field("months"));
    }
    let position = recurring_plans(handle)
        .await?
        .iter()
        .map(|plan| plan.position)
        .max()
        .unwrap_or(0)
        + 1;
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('crm_recurring_plan', $id) SET
                 company_ref = type::record('company', $company),
                 name = $name, months = <int>$months, position = <int>$position;",
        )
        .bind("company", company)
        .bind("id", id.clone())
        .bind("name", name)
        .bind("months", input.months)
        .bind("position", position)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::conflict("crm.plan_taken").on_field("name")
            } else {
                err
            }
        })?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name, months, position, version
             FROM type::record('crm_recurring_plan', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<RecurringPlan> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("crm.no_recurring_plan"))
}

/// Set a deal's recurring plan and the amount one period comes to. The
/// monthly figure is that amount over the plan's months, half up. Both
/// empty clears the plan and the monthly figure.
pub async fn set_recurring_plan(ctx: &Ctx, input: RecurringDraft) -> Result<Recurring> {
    let deal = deals::deal(ctx, input.id.trim()).await?;
    let company = deals::deal_company(ctx.handle(), &deal.row.id).await?;
    company::write_company(ctx.handle(), Some(&company))?;
    if deal.row.version != input.version {
        return Err(AppError::new("crm.stale").on_field("version"));
    }
    let places = depth::places(ctx).await?;
    let (plan, recurring, monthly) = match (tidy(input.plan), input.amount) {
        (None, None) => (String::new(), None, None),
        (Some(plan), Some(amount)) if amount >= Decimal::ZERO => {
            let months = plan_months(ctx.handle(), &plan).await?;
            let recurring = depth::kurus_of(amount, places)?;
            (plan, Some(recurring), Some(per_month(recurring, months)?))
        }
        (Some(_), None) => return Err(AppError::new("crm.bad_mrr").on_field("amount")),
        (None, Some(_)) => return Err(AppError::new("crm.bad_mrr").on_field("plan")),
        (Some(_), Some(_)) => return Err(AppError::new("crm.bad_mrr").on_field("amount")),
    };
    ctx.handle()
        .guarded(
            "IF $plan != '' AND type::record('crm_recurring_plan', $plan).company_ref != type::record('company', $company) {
                 THROW '{\"code\":\"crm.no_recurring_plan\",\"field\":\"plan\"}'
             };
             LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 recurring_plan = IF $plan = '' THEN NONE
                     ELSE type::record('crm_recurring_plan', $plan) END,
                 recurring_kurus = $recurring ?? NONE,
                 monthly_kurus = $monthly ?? NONE,
                 recurring_places = IF $plan = '' THEN NONE ELSE $places END,
                 monthly_places = IF $plan = '' THEN NONE ELSE $places END,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", deal.row.id.clone())
        .bind("version", input.version)
        .bind("plan", plan)
        .bind("recurring", recurring)
        .bind("monthly", monthly)
        .bind("places", i64::from(places))
        .run()
        .await?;
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, version, monthly_kurus,
                 IF recurring_plan = NONE THEN NONE ELSE record::id(recurring_plan) END AS recurring_plan,
                 IF recurring_plan = NONE THEN NONE ELSE recurring_plan.name END AS recurring_plan_name,
                 recurring_kurus
             FROM type::record('crm_deal', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", deal.row.id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Recurring> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("crm.no_such_deal"))?;
    row.plan = row.recurring_plan.clone();
    row.amount = row.recurring_kurus.map(|kurus| {
        (Decimal::from(kurus) / depth::scale_of(places))
            .normalize()
            .to_string()
    });
    Ok(row)
}

async fn plan_months(handle: &Handle, id: &str) -> Result<i64> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE months FROM type::record('crm_recurring_plan', $id)
             WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let months: Option<i64> = response.take(0).map_err(AppError::from)?;
    months.ok_or_else(|| AppError::not_found("crm.no_recurring_plan").on_field("plan"))
}

/// An amount over a plan's months, half up. A plan of no months is read as
/// one.
pub(crate) fn per_month(kurus: i64, months: i64) -> Result<i64> {
    let months = months.max(1);
    (Decimal::from(kurus) / Decimal::from(months))
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
        .to_i64()
        .ok_or_else(|| AppError::new("crm.amount_overflow"))
}

pub async fn plans(handle: &Handle) -> Result<Vec<PlanRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name, 0 AS steps, version
             FROM crm_activity_plan WHERE archived = false AND {READ_IN_REF} ORDER BY name ASC;
             SELECT record::id(plan) AS plan, count() AS steps
             FROM crm_activity_plan_step WHERE {READ_IN_REF} GROUP BY plan;",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<PlanRow> = response.take(0).map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Count {
        plan: String,
        steps: i64,
    }
    let counts: Vec<Count> = response.take(1).map_err(AppError::from)?;
    for row in rows.iter_mut() {
        row.steps = counts
            .iter()
            .find(|count| count.plan == row.id)
            .map(|count| count.steps)
            .unwrap_or(0);
    }
    Ok(rows)
}

async fn plan_row(handle: &Handle, id: &str) -> Result<PlanRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name, 0 AS steps, version
             FROM type::record('crm_activity_plan', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<PlanRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("crm.no_activity_plan"))
}

pub(crate) async fn activity_plan_company(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_activity_plan', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.no_activity_plan"))
}

async fn step_people(handle: &Handle, rows: &mut [StepRow]) -> Result<()> {
    for row in rows {
        if let Some(person) = row.person.clone() {
            row.person = Some(pipeline::email_of(handle, &person).await?);
        }
    }
    Ok(())
}

async fn step_rows(handle: &Handle, plan: &str) -> Result<Vec<StepRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(plan) AS plan, kind, summary,
                 days_after, assignee,
                 IF person = NONE THEN NONE ELSE record::id(person) END AS person,
                 sequence, version
             FROM crm_activity_plan_step
             WHERE plan = type::record('crm_activity_plan', $plan) AND {READ_IN_REF}
             ORDER BY sequence ASC, id ASC"
        ))
        .bind(("plan", plan.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<StepRow> = response.take(0).map_err(AppError::from)?;
    step_people(handle, &mut rows).await?;
    Ok(rows)
}

pub async fn plan(handle: &Handle, id: &str) -> Result<Plan> {
    let mut row = plan_row(handle, id).await?;
    let steps = step_rows(handle, &row.id).await?;
    row.steps = steps.len() as i64;
    Ok(Plan { row, steps })
}

pub async fn add_plan(handle: &Handle, input: NewPlan) -> Result<PlanRow> {
    let name = plan_name(&input.name)?;
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('crm_activity_plan', $id) SET
                 company_ref = type::record('company', $company), name = $name;",
        )
        .bind("company", company)
        .bind("id", id.clone())
        .bind("name", name)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::conflict("crm.plan_taken").on_field("name")
            } else {
                err
            }
        })?;
    plan_row(handle, &id).await
}

pub async fn add_step(handle: &Handle, input: NewStep) -> Result<StepRow> {
    let wanted = tidy(Some(input.plan))
        .or_else(|| tidy(input.id))
        .ok_or_else(|| AppError::not_found("crm.no_activity_plan").on_field("plan"))?;
    let plan = plan_row(handle, &wanted).await?;
    let company = activity_plan_company(handle, &plan.id).await?;
    company::write_company(handle, Some(&company))?;
    let kind = tidy(Some(input.kind)).unwrap_or_default();
    if !KINDS.contains(&kind.as_str()) {
        return Err(AppError::new("crm.bad_kind").on_field("kind"));
    }
    let summary = tidy(Some(input.summary)).unwrap_or_default();
    if summary.is_empty() || summary.chars().count() > 2000 {
        return Err(AppError::new("crm.plan_summary").on_field("summary"));
    }
    let assignee = tidy(input.assignee).unwrap_or_else(|| "salesperson".into());
    if !ASSIGNEES.contains(&assignee.as_str()) {
        return Err(AppError::new("crm.bad_assignee").on_field("assignee"));
    }
    let person = match (assignee.as_str(), tidy(input.person)) {
        ("person", Some(email)) => pipeline::a_worker(handle, &email, "person", &company).await?,
        ("person", None) => return Err(AppError::new("crm.plan_person").on_field("person")),
        _ => String::new(),
    };
    let sequence = next_sequence(handle, &plan.id).await?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('crm_activity_plan_step', $id) SET
                 company_ref = type::record('company', $company),
                 plan = type::record('crm_activity_plan', $plan),
                 kind = $kind, summary = $summary,
                 days_after = <int>$days,
                 assignee = $assignee,
                 person = IF $person = '' THEN NONE
                     ELSE type::record('app_user', $person) END,
                 sequence = <int>$sequence;",
        )
        .bind("company", company)
        .bind("id", id.clone())
        .bind("plan", plan.id)
        .bind("kind", kind)
        .bind("summary", summary)
        .bind("days", due_days(input.days_after))
        .bind("assignee", assignee)
        .bind("person", person)
        .bind("sequence", sequence)
        .run()
        .await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(plan) AS plan, kind, summary,
                 days_after, assignee,
                 IF person = NONE THEN NONE ELSE record::id(person) END AS person,
                 sequence, version
             FROM type::record('crm_activity_plan_step', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<StepRow> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("crm.no_activity_plan"))?;
    step_people(handle, std::slice::from_mut(&mut row)).await?;
    Ok(row)
}

async fn next_sequence(handle: &Handle, plan: &str) -> Result<i64> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE sequence FROM crm_activity_plan_step
             WHERE plan = type::record('crm_activity_plan', $plan) AND {READ_IN_REF}
             ORDER BY sequence DESC LIMIT 1"
        ))
        .bind(("plan", plan.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(found.first().copied().unwrap_or(0) + 10)
}

/// Every step of the plan on the lead, in one transaction, the day each is
/// due counted from the day the plan is applied. A merged lead is refused.
pub async fn apply(ctx: &Ctx, input: Apply) -> Result<Applied> {
    let wanted = tidy(Some(input.plan))
        .or_else(|| tidy(input.id))
        .ok_or_else(|| AppError::not_found("crm.no_activity_plan").on_field("plan"))?;
    let plan = plan(ctx.handle(), &wanted).await?;
    let lead = pipeline::lead_row(ctx.handle(), input.lead.trim()).await?;
    let company = pipeline::lead_company(ctx.handle(), &lead.id).await?;
    if activity_plan_company(ctx.handle(), &plan.row.id).await? != company {
        return Err(AppError::not_found("crm.no_activity_plan").on_field("plan"));
    }
    company::write_company(ctx.handle(), Some(&company))?;
    crate::merge::refuse_merged(&lead.id, &lead.merged_into)?;
    if plan.steps.is_empty() {
        return Err(AppError::new("crm.plan_empty").on_field("plan"));
    }
    let base = match tidy(input.on) {
        Some(day) => chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map_err(|_| AppError::new("crm.bad_day").on_field("on"))?,
        None => ctx.today().date,
    };
    let salesperson = match lead.salesperson.as_deref() {
        Some(email) => Some(pipeline::person(ctx.handle(), email, "lead").await?),
        None => None,
    };
    let mut rows = Vec::new();
    for step in &plan.steps {
        let due = base
            .checked_add_days(Days::new(step.days_after as u64))
            .ok_or_else(|| AppError::new("crm.bad_day").on_field("daysAfter"))?
            .format("%Y-%m-%d")
            .to_string();
        let person = match step.assignee.as_str() {
            "person" => match step.person.as_deref() {
                Some(email) => Some(pipeline::person(ctx.handle(), email, "person").await?),
                None => None,
            },
            _ => salesperson.clone(),
        };
        rows.push(serde_json::json!({
            "kind": step.kind,
            "text": step.summary,
            "due": due,
            "person": person.unwrap_or_default(),
        }));
    }
    let made = rows.len() as i64;
    ctx.handle()
        .guarded(
            "FOR $step IN $steps {
                 CREATE crm_activity SET
                     company_ref = type::record('company', $company),
                     lead = type::record('crm_lead', $lead),
                     kind = $step.kind,
                     text = $step.text,
                     due_on = $step.due,
                     person = IF $step.person = '' THEN NONE
                         ELSE type::record('app_user', $step.person) END;
             };",
        )
        .bind("company", company)
        .bind("lead", lead.id.clone())
        .bind("steps", rows)
        .run()
        .await?;
    Ok(Applied {
        plan: plan.row.id,
        lead: lead.id,
        on: base.format("%Y-%m-%d").to_string(),
        made,
    })
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.recurring_plans",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The recurring plans: monthly, yearly and the ones the owner added",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { out(&recurring_plans(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "crm.add_recurring_plan",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A named recurring plan and the number of months it spans",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&add_recurring_plan(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.set_recurring_plan",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a deal's recurring plan and the amount one period comes to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&set_recurring_plan(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.activity_plans",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The activity plans and how many steps each has",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { out(&plans(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "crm.activity_plan",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One activity plan and its steps, in order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&plan(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "crm.add_activity_plan",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A named activity plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&add_plan(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.add_plan_step",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "One step of an activity plan: kind, words, days after and who gets it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&add_step(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.apply_activity_plan",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write every step of a plan on a lead, in one step",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { out(&apply(&ctx, read(input)?).await?) }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_monthly_figure_is_a_period_over_its_months_half_up() {
        assert_eq!(per_month(12000, 12).unwrap(), 1000);
        assert_eq!(per_month(3000, 1).unwrap(), 3000);
        assert_eq!(per_month(1000, 3).unwrap(), 333);
        assert_eq!(per_month(1001, 3).unwrap(), 334);
        assert_eq!(per_month(5000, 0).unwrap(), 5000);
    }

    #[test]
    fn a_plan_name_is_trimmed_and_bounded() {
        assert_eq!(plan_name("  Qualification  ").unwrap(), "Qualification");
        assert!(plan_name("   ").is_err());
        assert!(plan_name(&"x".repeat(81)).is_err());
    }

    #[test]
    fn a_step_s_negative_days_is_nought() {
        assert_eq!(due_days(Some(-3)), 0);
        assert_eq!(due_days(Some(4)), 4);
        assert_eq!(due_days(None), 0);
    }
}
