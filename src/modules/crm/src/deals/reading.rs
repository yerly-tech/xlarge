use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::depth;
use crate::model::{
    Activity, Deal, DealFigure, DealFigures, DealFilter, DealOutcome, DealRow, Stage,
};
use crate::pipeline::{self, ACTIVITY_FIELDS};

use super::pipelines::open_of;

const DEAL_FIELDS: &str = "record::id(id) AS id, title, record::id(partner) AS partner, \
     partner.name AS partner_name, amount, monthly_kurus, \
     IF recurring_plan = NONE THEN NONE ELSE record::id(recurring_plan) END AS recurring_plan, \
     IF recurring_plan = NONE THEN NONE ELSE recurring_plan.name END AS recurring_plan_name, \
     recurring_kurus, monthly_places, recurring_places, \
     IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson, \
     record::id(stage) AS stage, stage.name AS stage_name, \
     IF stage.pipeline = NONE THEN NONE ELSE record::id(stage.pipeline) END AS pipeline, \
     IF stage.pipeline = NONE THEN NONE ELSE stage.pipeline.name END AS pipeline_name, \
     IF lead = NONE THEN NONE ELSE record::id(lead) END AS lead, \
     contact, email, phone, message, note, state, \
     IF lost_reason = NONE THEN NONE ELSE record::id(lost_reason) END AS lost_reason, \
     IF lost_reason = NONE THEN NONE ELSE lost_reason.name END AS lost_reason_name, \
     lost_note, decided_on, entered_on, robot_on, quote, version";

pub async fn deal_row(handle: &Handle, id: &str) -> Result<DealRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {DEAL_FIELDS} FROM type::record('crm_deal', $id)
             WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<DealRow> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("crm.no_such_deal").on_field("deal"))?;
    if let Some(person) = row.salesperson.clone() {
        row.salesperson = Some(pipeline::email_of(handle, &person).await?);
    }
    Ok(row)
}

/// A deal as a person is shown it: its recurring amounts in minor units of the
/// workspace's currency, whatever places they were kept at.
pub(crate) async fn shown_row(ctx: &Ctx, id: &str) -> Result<DealRow> {
    let mut row = deal_row(ctx.handle(), id).await?;
    at_places(&mut row, depth::places(ctx).await?)?;
    Ok(row)
}

fn at_places(row: &mut DealRow, places: u32) -> Result<()> {
    if let Some(minor) = row.monthly_kurus {
        row.monthly_kurus = Some(depth::kept_at(minor, row.monthly_places, places)?);
        row.monthly_places = Some(i64::from(places));
    }
    if let Some(minor) = row.recurring_kurus {
        row.recurring_kurus = Some(depth::kept_at(minor, row.recurring_places, places)?);
        row.recurring_places = Some(i64::from(places));
    }
    Ok(())
}

pub(crate) async fn deal_company(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_deal', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.no_such_deal").on_field("deal"))
}

async fn activities(ctx: &Ctx, deal: &str) -> Result<Vec<Activity>> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ACTIVITY_FIELDS} FROM crm_activity
             WHERE deal = type::record('crm_deal', $deal) AND {READ_IN_REF} ORDER BY id"
        ))
        .bind(("deal", deal.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Activity> = response.take(0).map_err(AppError::from)?;
    pipeline::activity_people(ctx.handle(), &mut rows).await?;
    pipeline::mirror_deal(ctx, deal).await?;
    for row in &mut rows {
        pipeline::say_activity(ctx.language(), row);
    }
    Ok(rows)
}

pub async fn deal(ctx: &Ctx, id: &str) -> Result<Deal> {
    let mut row = shown_row(ctx, id).await?;
    // No meetings module mounted is no meetings, never a failure (spec 196,
    // ADR 0050).
    let meetings = crate::meetings::on_deal(ctx, &crate::meetings::reference(&row.id)).await?;
    row.next_meeting = crate::meetings::next_of(&meetings, ctx.now())
        .map(|meeting| crate::meetings::shown(&meeting));
    let items = activities(ctx, &row.id).await?;
    let active = row.state == "active";
    Ok(Deal {
        decided: row.state == "won" || row.state == "lost",
        active,
        can_schedule: active && crate::meetings::calendar(ctx).is_some(),
        row,
        meetings,
        activities: items,
    })
}

pub async fn deals(ctx: &Ctx, page: Page, filter: DealFilter) -> Result<Listing<DealRow>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    conditions.push(READ_IN_REF);
    if let Some(pipeline) = tidy(filter.pipeline) {
        conditions.push("stage.pipeline = type::record('crm_pipeline', $pipeline)");
        binds.push(("pipeline", serde_json::json!(pipeline)));
    }
    // Active when nobody asked, including the first open of the list.
    let state = tidy(filter.state).unwrap_or_else(|| "active".to_string());
    if !matches!(state.as_str(), "active" | "won" | "lost") {
        return Err(AppError::new("crm.bad_state").on_field("state"));
    }
    conditions.push("state = $state");
    binds.push(("state", serde_json::json!(state)));
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(title) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    let mut listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "crm_deal",
            fields: DEAL_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &DealRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let places = depth::places(ctx).await?;
    for row in &mut listing.rows {
        at_places(row, places)?;
        if let Some(person) = row.salesperson.clone() {
            row.salesperson = Some(pipeline::email_of(ctx.handle(), &person).await?);
        }
    }
    // One question for the page's deals, not one per row. No meetings module
    // mounted is no next meeting (spec 196, ADR 0050).
    let ids: Vec<String> = listing
        .rows
        .iter()
        .map(|row| crate::meetings::reference(&row.id))
        .collect();
    let upcoming = crate::meetings::upcoming(ctx, &ids).await?;
    for row in &mut listing.rows {
        let found = crate::meetings::reference(&row.id);
        row.next_meeting = upcoming
            .iter()
            .find(|meeting| meeting.deal.as_deref() == Some(found.as_str()))
            .map(crate::meetings::shown);
    }
    Ok(listing)
}

/// The open stages of this deal's pipeline, for the move picker.
pub async fn open_deal_stages(handle: &Handle, deal: &str) -> Result<Listing<Stage>> {
    let row = deal_row(handle, deal).await?;
    let pipeline = row
        .pipeline
        .ok_or_else(|| AppError::new("crm.no_pipeline").on_field("pipeline"))?;
    Ok(Listing {
        rows: open_of(handle, &pipeline).await?,
        next_cursor: None,
    })
}
/// Active deals by pipeline and stage, and won and lost apart. Both sums are
/// the database's, read back as decimal text so an amount never passes
/// through a float (design 5). A stage with no active deal is still listed.
pub async fn figures(handle: &Handle) -> Result<DealFigures> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(stage) AS stage, count() AS deals,
                    <string> <decimal> math::sum(amount) AS amount
             FROM crm_deal WHERE state = 'active' AND {READ_IN_REF} GROUP BY stage;
             SELECT state, count() AS deals,
                    <string> <decimal> math::sum(amount) AS amount
             FROM crm_deal WHERE state IN ['won', 'lost'] AND {READ_IN_REF} GROUP BY state;",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let by_stage: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let by_outcome: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
    let mut stages = Vec::new();
    for stage in pipeline::stages(handle).await? {
        let Some(pipeline) = stage.pipeline.clone() else {
            continue;
        };
        let Some(pipeline_name) = stage.pipeline_name.clone() else {
            continue;
        };
        let found = by_stage
            .iter()
            .find(|row| row["stage"].as_str() == Some(stage.id.as_str()));
        stages.push(DealFigure {
            deals: found.map(|row| a_count(&row["deals"])).unwrap_or(0),
            amount: match found {
                Some(row) => a_sum(&row["amount"])?,
                None => Decimal::ZERO,
            },
            id: stage.id.clone(),
            pipeline,
            pipeline_name,
            stage: stage.id,
            stage_name: stage.name,
        });
    }
    let mut outcomes = Vec::new();
    for state in ["won", "lost"] {
        let found = by_outcome
            .iter()
            .find(|row| row["state"].as_str() == Some(state));
        outcomes.push(DealOutcome {
            deals: found.map(|row| a_count(&row["deals"])).unwrap_or(0),
            amount: match found {
                Some(row) => a_sum(&row["amount"])?,
                None => Decimal::ZERO,
            },
            id: state.to_string(),
            state: state.to_string(),
        });
    }
    Ok(DealFigures { stages, outcomes })
}

fn a_count(value: &serde_json::Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|n| i64::try_from(n).ok()))
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0)
}

/// The database's sum, as text. A trailing `dec` is the decimal's own mark.
pub(super) fn a_sum(value: &serde_json::Value) -> Result<Decimal> {
    let text = match value {
        serde_json::Value::String(text) => text.trim().trim_end_matches("dec").to_string(),
        serde_json::Value::Null => return Ok(Decimal::ZERO),
        // The error names the kind the database answered with, never the
        // value: a 500's parameters reach the log, and an amount is the
        // company's own figure (ADR 0007).
        other => {
            return Err(AppError::internal("action.bad_output").with("kind", json_kind(other)));
        }
    };
    Decimal::from_str_exact(text.trim()).map_err(|_| AppError::internal("action.bad_output"))
}

fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

pub(super) async fn salesperson_id(handle: &Handle, deal: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END
             FROM type::record('crm_deal', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", deal.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.flatten())
}
