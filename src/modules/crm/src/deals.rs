//! Deals and pipelines (spec 174). A deal is not a lead: a customer, an
//! amount, a salesperson and a stage. The stage's pipeline is the deal's.
//! The stage robot runs under its own name through the script door, granted
//! only the three writes below. It has no clock: the job counts the
//! workspace's day and hands the deal to one action.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    Activity, At, Deal, DealFigure, DealFigures, DealFilter, DealOutcome, DealRef, DealRow, Losing,
    MovingDeal, NewDeal, NewPipeline, PipelineRow, Stage, StageRobot,
};
use crate::pipeline::{self, ACTIVITY_FIELDS, SALES};

const PIPELINE_FIELDS: &str = "record::id(id) AS id, name, position, version";
const DEAL_FIELDS: &str = "record::id(id) AS id, title, record::id(partner) AS partner, \
     partner.name AS partner_name, amount, monthly_kurus, \
     IF recurring_plan = NONE THEN NONE ELSE record::id(recurring_plan) END AS recurring_plan, \
     IF recurring_plan = NONE THEN NONE ELSE recurring_plan.name END AS recurring_plan_name, \
     recurring_kurus, \
     IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson, \
     record::id(stage) AS stage, stage.name AS stage_name, \
     IF stage.pipeline = NONE THEN NONE ELSE record::id(stage.pipeline) END AS pipeline, \
     IF stage.pipeline = NONE THEN NONE ELSE stage.pipeline.name END AS pipeline_name, \
     IF lead = NONE THEN NONE ELSE record::id(lead) END AS lead, \
     contact, email, phone, message, note, state, \
     IF lost_reason = NONE THEN NONE ELSE record::id(lost_reason) END AS lost_reason, \
     IF lost_reason = NONE THEN NONE ELSE lost_reason.name END AS lost_reason_name, \
     lost_note, decided_on, entered_on, robot_on, quote, version";

const ROBOTS: [&str; 3] = ["remind", "todo", "quote"];

/// The robot's own name in the chain: `script:crm-stage-robot`.
pub const ROBOT_NAME: &str = "crm-stage-robot";

/// What the robot runs. No clock, no files, no network: one call, named by
/// the job, of the deal the job names.
pub const ROBOT_SOURCE: &str = "call(input.action, #{ deal: input.deal });";

/// The only writes the robot is granted.
pub const ROBOT_GRANTS: [&str; 3] = ["crm.robot_remind", "crm.robot_todo", "crm.robot_quote"];

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn an_amount(given: Option<Decimal>) -> Result<Option<Decimal>> {
    match given {
        Some(n) if n < Decimal::ZERO => Err(AppError::new("crm.bad_amount").on_field("amount")),
        other => Ok(other),
    }
}

/// Sales, created once. A second call finds the same row.
pub async fn sales_id(handle: &Handle) -> Result<String> {
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM crm_pipeline
                 WHERE name = $name AND company_ref = type::record('company', $company) LIMIT 1) = 0 {
                 CREATE crm_pipeline SET company_ref = type::record('company', $company),
                     name = $name, position = 1;
             };",
        )
        .bind("company", company.clone())
        .bind("name", SALES)
        .run()
        .await?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM crm_pipeline
             WHERE name = $name AND company_ref = type::record('company', $company) ORDER BY id LIMIT 1",
        )
        .bind(("name", SALES.to_string()))
        .bind(("company", company))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("crm.no_pipeline"))
}

/// Attach every stage that has no pipeline to Sales. Writes no deal.
/// Running it again changes nothing.
pub async fn carry(handle: &Handle) -> Result<()> {
    let company = company::write_company(handle, None)?;
    let sales = sales_id(handle).await?;
    handle
        .guarded(
            "UPDATE crm_stage SET pipeline = type::record('crm_pipeline', $sales),
                 version = version + 1
             WHERE pipeline = NONE AND company_ref = type::record('company', $company);",
        )
        .bind("company", company)
        .bind("sales", sales)
        .run()
        .await?;
    Ok(())
}

pub async fn require_pipeline(handle: &Handle, id: &str) -> Result<PipelineRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PIPELINE_FIELDS} FROM type::record('crm_pipeline', $id)
             WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<PipelineRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("crm.no_such_pipeline").on_field("pipeline"))
}

pub(crate) async fn pipeline_company(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_pipeline', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.no_such_pipeline").on_field("pipeline"))
}

pub async fn pipelines(handle: &Handle) -> Result<Vec<PipelineRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PIPELINE_FIELDS} FROM crm_pipeline WHERE {READ_IN_REF} ORDER BY position"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_pipeline(handle: &Handle, input: NewPipeline) -> Result<PipelineRow> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::new("crm.no_pipeline").on_field("name"));
    }
    let position = pipelines(handle)
        .await?
        .iter()
        .map(|pipeline| pipeline.position)
        .max()
        .unwrap_or(0)
        + 1;
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('crm_pipeline', $id) SET
                 company_ref = type::record('company', $company), name = $name, position = $position;",
        )
        .bind("company", company)
        .bind("id", &id)
        .bind("name", name)
        .bind("position", position)
        .run()
        .await?;
    require_pipeline(handle, &id).await
}

/// The open stages of one pipeline, lowest first. Sales for a lead.
pub async fn open_of(handle: &Handle, pipeline: &str) -> Result<Vec<Stage>> {
    Ok(pipeline::stages(handle)
        .await?
        .into_iter()
        .filter(|stage| !stage.archived && stage.pipeline.as_deref() == Some(pipeline))
        .collect())
}

pub async fn first_of(handle: &Handle, pipeline: &str) -> Result<Option<String>> {
    Ok(open_of(handle, pipeline)
        .await?
        .into_iter()
        .next()
        .map(|stage| stage.id))
}

async fn a_customer(handle: &Handle, partner: &str) -> Result<()> {
    match xlarge_module_partners::published::kind_of(handle, partner).await? {
        Some(kind) if kind == "customer" || kind == "both" => Ok(()),
        Some(_) => Err(AppError::new("crm.not_a_customer").on_field("partner")),
        None => Err(AppError::not_found("crm.no_such_partner").on_field("partner")),
    }
}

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
    let mut row = deal_row(ctx.handle(), id).await?;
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
    for row in &mut listing.rows {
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

#[allow(clippy::too_many_arguments)]
async fn insert_deal(
    ctx: &Ctx,
    title: &str,
    partner: &str,
    amount: Option<Decimal>,
    pipeline: &str,
    salesperson: Option<String>,
    lead: Option<String>,
    contact: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    note: Option<String>,
) -> Result<String> {
    let company = match lead.as_deref() {
        Some(lead) => pipeline::lead_company(ctx.handle(), lead).await?,
        None => company::write_company(ctx.handle(), None)?,
    };
    company::write_company(ctx.handle(), Some(&company))?;
    if pipeline_company(ctx.handle(), pipeline).await? != company {
        return Err(AppError::not_found("crm.no_such_pipeline").on_field("pipeline"));
    }
    let stage = first_of(ctx.handle(), pipeline)
        .await?
        .ok_or_else(|| AppError::new("crm.no_stage").on_field("stage"))?;
    if pipeline::stage_company(ctx.handle(), &stage).await? != company {
        return Err(AppError::not_found("crm.no_such_stage").on_field("stage"));
    }
    let id = ids::new_id();
    // The check and the insert are one script. A second caller that passes
    // the check in the same moment loses on the unique index and keeps the
    // deal the first one wrote. The text stays a literal at the call: a
    // variable here is a value the query scan cannot see was written here.
    let amount = an_amount(amount)?.map(|amount| amount.to_string());
    let today = today(ctx);
    let written = if lead.is_some() {
        ctx.handle()
            .guarded(
                "LET $have = (SELECT VALUE record::id(id) FROM crm_deal
             WHERE lead = type::record('crm_lead', $lead)
               AND company_ref = type::record('company', $company) LIMIT 1);
         IF array::len($have) = 0 {
             CREATE type::record('crm_deal', $id) SET
                 company_ref = type::record('company', $company),
                 title = $title, partner = type::record('partner', $partner),
                 amount = IF $amount THEN <decimal>$amount ELSE 0dec END,
                 salesperson = IF $salesperson THEN type::record('app_user', $salesperson) ELSE NONE END,
                 stage = type::record('crm_stage', $stage),
                 lead = type::record('crm_lead', $lead),
                 contact = $contact ?? NONE, email = $email ?? NONE, phone = $phone ?? NONE,
                 note = $note ?? NONE, entered_on = $today;
         };",
            )
            .bind("company", company)
            .bind("id", &id)
            .bind("title", title)
            .bind("partner", partner)
            .bind("amount", amount)
            .bind("salesperson", salesperson)
            .bind("stage", &stage)
            .bind("lead", lead.clone())
            .bind("contact", contact)
            .bind("email", email)
            .bind("phone", phone)
            .bind("note", note)
            .bind("today", today)
            .run()
            .await
    } else {
        ctx.handle()
            .guarded(
                "CREATE type::record('crm_deal', $id) SET
             company_ref = type::record('company', $company),
             title = $title, partner = type::record('partner', $partner),
             amount = IF $amount THEN <decimal>$amount ELSE 0dec END,
             salesperson = IF $salesperson THEN type::record('app_user', $salesperson) ELSE NONE END,
             stage = type::record('crm_stage', $stage),
             lead = NONE,
             contact = $contact ?? NONE, email = $email ?? NONE, phone = $phone ?? NONE,
             note = $note ?? NONE, entered_on = $today;",
            )
            .bind("company", company)
            .bind("id", &id)
            .bind("title", title)
            .bind("partner", partner)
            .bind("amount", amount)
            .bind("salesperson", salesperson)
            .bind("stage", &stage)
            .bind("lead", lead.clone())
            .bind("contact", contact)
            .bind("email", email)
            .bind("phone", phone)
            .bind("note", note)
            .bind("today", today)
            .run()
            .await
    };
    match written {
        Ok(_) => {}
        Err(err) if err.code == "db.duplicate" && lead.is_some() => {}
        Err(err) => return Err(err),
    }
    if let Some(lead_id) = lead.as_deref()
        && let Some(existing) = deal_for_lead(ctx.handle(), lead_id).await?
    {
        return Ok(existing);
    }
    Ok(id)
}

/// A deal for a customer the workspace already has, with no lead.
pub async fn open_deal(ctx: &Ctx, input: NewDeal) -> Result<DealRow> {
    let handle = ctx.handle();
    let partner = input.partner.trim().to_string();
    a_customer(handle, &partner).await?;
    let pipeline = match tidy(input.pipeline) {
        Some(id) => {
            require_pipeline(handle, &id).await?;
            id
        }
        None => sales_id(handle).await?,
    };
    let salesperson = match tidy(input.salesperson) {
        Some(email) => Some(pipeline::person(handle, &email, "salesperson").await?),
        None => Some(ctx.principal().user.clone()),
    };
    let id = insert_deal(
        ctx,
        input.title.trim(),
        &partner,
        input.amount,
        &pipeline,
        salesperson,
        None,
        tidy(input.contact),
        tidy(input.email),
        tidy(input.phone),
        tidy(input.note),
    )
    .await?;
    deal_row(handle, &id).await
}

async fn deal_for_lead(handle: &Handle, lead: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM crm_deal
             WHERE lead = type::record('crm_lead', $lead) AND {READ_IN_REF} LIMIT 1"
        ))
        .bind(("lead", lead.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn won_pipeline(handle: &Handle, lead: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE IF won_pipeline = NONE THEN NONE ELSE record::id(won_pipeline) END
             FROM type::record('crm_lead', $lead) WHERE {READ_IN_REF}"
        ))
        .bind(("lead", lead.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.flatten())
}

/// Point the deal at this stay's draft. Already pointing there writes
/// nothing. A crash after the draft can call this again.
async fn point_quote(handle: &Handle, deal: &str, quote: &str) -> Result<()> {
    let now = deal_row(handle, deal).await?;
    let company = deal_company(handle, deal).await?;
    company::write_company(handle, Some(&company))?;
    if now.quote.as_deref() == Some(quote) {
        return Ok(());
    }
    let written = handle
        .guarded(
            "LET $kept = (UPDATE type::record('crm_deal', $id) SET quote = $quote,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($kept) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", deal)
        .bind("version", now.version)
        .bind("quote", quote)
        .run()
        .await;
    match written {
        Ok(_) => Ok(()),
        Err(err) if err.code == "crm.stale" => {
            let again = deal_row(handle, deal).await?;
            if again.quote.as_deref() == Some(quote) {
                Ok(())
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

async fn remember_quote(handle: &Handle, deal: &str, version: i64, quote: &str) -> Result<()> {
    let company = deal_company(handle, deal).await?;
    company::write_company(handle, Some(&company))?;
    let written = handle
        .guarded(
            "LET $kept = (UPDATE type::record('crm_deal', $id) SET quote = $quote,
                 version = version + 1
             WHERE version = $version AND quote = NONE
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($kept) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", deal)
        .bind("version", version)
        .bind("quote", quote)
        .run()
        .await;
    match written {
        Ok(_) => Ok(()),
        // The other win already stored this draft, or one like it.
        Err(err) if err.code == "crm.stale" => {
            let now = deal_row(handle, deal).await?;
            if now.quote.is_some() {
                Ok(())
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

/// The draft a won lead opens, named by the lead. The same lead is the same
/// draft, so a crash after the write and before the deal remembers it does
/// not open a second one (design rule 8). Letters and digits only: it is a
/// record id, and it is not a stay's id, so the robot leaves it.
pub(crate) fn lead_quote_key(lead_id: &str) -> String {
    let id: String = lead_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    format!("q{id}")
}

async fn draft_stay(ctx: &Ctx, deal: &DealRow, by: &str, key: &str) -> Result<String> {
    let company = deal_company(ctx.handle(), &deal.id).await?;
    xlarge_module_sales::published::draft_quote_by_key(
        ctx,
        &deal.partner,
        Some(deal.title.clone()),
        by,
        key,
        &company,
    )
    .await
}

/// The one deal a won lead opens, in the pipeline picked (Sales when none),
/// and a quote draft when the workspace has sales. A second call keeps that
/// deal and does not open a second draft.
pub async fn from_lead(ctx: &Ctx, lead_id: &str, pipeline: Option<&str>) -> Result<String> {
    let handle = ctx.handle();
    if let Some(existing) = deal_for_lead(handle, lead_id).await? {
        let deal = deal_row(handle, &existing).await?;
        if deal.quote.is_none() && ctx.workspace_has("sales") {
            let by = salesperson_id(handle, &existing)
                .await?
                .unwrap_or_else(|| ctx.principal().user.clone());
            let quote = draft_stay(ctx, &deal, &by, &lead_quote_key(lead_id)).await?;
            xlarge_platform::utm::copy(handle, "lead", lead_id, "quote", &quote).await?;
            remember_quote(handle, &existing, deal.version, &quote).await?;
        }
        return Ok(existing);
    }
    let lead = pipeline::lead_row(handle, lead_id).await?;
    let partner = lead
        .partner
        .clone()
        .ok_or_else(|| AppError::new("crm.no_partner").on_field("partner"))?;
    let pipeline = match pipeline
        .map(str::to_string)
        .or(won_pipeline(handle, lead_id).await?)
    {
        Some(id) => id,
        None => sales_id(handle).await?,
    };
    let salesperson = match lead.salesperson.clone() {
        Some(email) => Some(pipeline::person(handle, &email, "salesperson").await?),
        None => None,
    };
    let id = insert_deal(
        ctx,
        &lead.title,
        &partner,
        Some(lead.worth),
        &pipeline,
        salesperson.clone(),
        Some(lead.id.clone()),
        lead.contact.clone(),
        lead.email.clone(),
        lead.phone.clone(),
        lead.note.clone(),
    )
    .await?;
    if ctx.workspace_has("sales") {
        let deal = deal_row(handle, &id).await?;
        let by = salesperson.unwrap_or_else(|| ctx.principal().user.clone());
        let quote = draft_stay(ctx, &deal, &by, &lead_quote_key(lead_id)).await?;
        xlarge_platform::utm::copy(handle, "lead", lead_id, "quote", &quote).await?;
        remember_quote(handle, &id, deal.version, &quote).await?;
    }
    Ok(id)
}

fn the_version_read(deal: &DealRow, id: &str, version: i64) -> Result<()> {
    if deal.version != version {
        return Err(AppError::new("crm.stale")
            .with("id", id)
            .on_field("version"));
    }
    Ok(())
}

pub async fn move_deal(ctx: &Ctx, input: MovingDeal) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &input.id).await?;
    let company = deal_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &input.id, input.version)?;
    if deal.state != "active" {
        return Err(AppError::new("crm.closed").on_field("stage"));
    }
    let stage = pipeline::stage(handle, &input.stage).await?;
    if stage.pipeline != deal.pipeline {
        return Err(AppError::new("crm.stage_other_pipeline").on_field("stage"));
    }
    if pipeline::stage_company(handle, &input.stage).await? != company {
        return Err(AppError::not_found("crm.no_such_stage").on_field("stage"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 stage = type::record('crm_stage', $stage),
                 entered_on = $today, robot_on = NONE, version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("stage", &input.stage)
        .bind("today", today(ctx))
        .run()
        .await?;
    deal_row(handle, &input.id).await
}

/// Won. The stage stays, so a later reopen is back where it was. Already won
/// is left as it is: a second click does not move the version.
pub async fn win_deal(ctx: &Ctx, at: At) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &at.id).await?;
    let company = deal_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &at.id, at.version)?;
    if deal.state == "won" {
        return Ok(deal);
    }
    if deal.state != "active" {
        return Err(AppError::new("crm.deal_cannot_move").on_field("state"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 state = 'won', lost_reason = NONE, lost_note = NONE,
                 decided_on = $today, version = version + 1
             WHERE version = $version AND state = 'active'
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .run()
        .await?;
    deal_row(handle, &at.id).await
}

/// Lost, with one of the reasons spec 091 already keeps. A note may come
/// with it. A note alone is refused. Already lost is left as it is.
pub async fn lose_deal(ctx: &Ctx, input: Losing) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &input.id).await?;
    let company = deal_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &input.id, input.version)?;
    if deal.state == "lost" {
        return Ok(deal);
    }
    if deal.state != "active" {
        return Err(AppError::new("crm.deal_cannot_move").on_field("state"));
    }
    let Some(reason) = tidy(input.reason) else {
        return Err(AppError::new("crm.reason_needed").on_field("reason"));
    };
    if !pipeline::reasons(handle)
        .await?
        .iter()
        .any(|known| known.id == reason)
    {
        return Err(AppError::not_found("crm.no_such_reason").on_field("reason"));
    }
    if pipeline::reason_company(handle, &reason).await? != company {
        return Err(AppError::not_found("crm.no_such_reason").on_field("reason"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 state = 'lost',
                 lost_reason = type::record('crm_reason', $reason),
                 lost_note = $note ?? NONE,
                 decided_on = $today, version = version + 1
             WHERE version = $version AND state = 'active'
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("reason", reason)
        .bind("note", tidy(input.note))
        .bind("today", today(ctx))
        .run()
        .await?;
    deal_row(handle, &input.id).await
}

/// Back to active, in the stage it left. This is a new stay only as far as a
/// move already is: the day it entered becomes today and the robot's mark is
/// cleared. The stage does not change, and nothing is written on the deal.
/// Already active is left as it is.
pub async fn reopen_deal(ctx: &Ctx, at: At) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &at.id).await?;
    let company = deal_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &at.id, at.version)?;
    if deal.state == "active" {
        return Ok(deal);
    }
    if deal.state != "won" && deal.state != "lost" {
        return Err(AppError::new("crm.deal_cannot_move").on_field("state"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 state = 'active', lost_reason = NONE, lost_note = NONE,
                 decided_on = NONE, entered_on = $today, robot_on = NONE,
                 version = version + 1
             WHERE version = $version AND state IN ['won', 'lost']
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .run()
        .await?;
    deal_row(handle, &at.id).await
}

pub async fn set_stage_robot(handle: &Handle, input: StageRobot) -> Result<Stage> {
    let robot = tidy(input.robot).filter(|robot| robot != "none");
    if let Some(robot) = &robot
        && !ROBOTS.contains(&robot.as_str())
    {
        return Err(AppError::new("crm.bad_robot").on_field("robot"));
    }
    let days = input.days;
    if let Some(days) = days
        && days < 0
    {
        return Err(AppError::new("crm.bad_days").on_field("days"));
    }
    if robot.is_some() && days.is_none() {
        return Err(AppError::new("crm.bad_days").on_field("days"));
    }
    let company = pipeline::stage_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    handle
        .guarded(
            "LET $set = (UPDATE type::record('crm_stage', $id) SET
                 days = $days ?? NONE,
                 robot = IF ($robot ?? 'none') = 'none' OR $robot = '' THEN NONE ELSE $robot END,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($set) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("days", days)
        .bind("robot", robot)
        .run()
        .await?;
    pipeline::stage(handle, &input.id).await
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
fn a_sum(value: &serde_json::Value) -> Result<Decimal> {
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

async fn salesperson_id(handle: &Handle, deal: &str) -> Result<Option<String>> {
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

fn action_of(robot: &str) -> Option<&'static str> {
    match robot {
        "remind" => Some("crm.robot_remind"),
        "todo" => Some("crm.robot_todo"),
        "quote" => Some("crm.robot_quote"),
        _ => None,
    }
}

/// One action for each deal that has sat in its stage for the stage's whole
/// days, counted in the workspace's own day. The mark is written after the
/// script returns, so a crash before it leaves the deal for the next night.
/// Each write is still once for that stay: the to-do and the draft are named
/// by the deal and the day it entered the stage (design rule 8). Moving the
/// deal, so that day changes, is a new stay and may act again.
pub async fn stage_robot(ctx: &Ctx) -> Result<usize> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Waiting {
        id: String,
        entered_on: String,
        days: i64,
        robot: String,
    }
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, entered_on, stage.days AS days, stage.robot AS robot
             FROM crm_deal
             WHERE state = 'active' AND robot_on = NONE
                 AND stage.robot != NONE AND stage.days != NONE AND {READ_IN_REF}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    let day = today(ctx);
    let mut acted = 0usize;
    for deal in waiting {
        let Some(action) = action_of(&deal.robot) else {
            tracing::warn!(deal = %deal.id, robot = %deal.robot, "stage robot: not one of the three");
            continue;
        };
        let sat = xlarge_platform::plan::days_between(&deal.entered_on, &day).unwrap_or(0);
        if sat < deal.days {
            continue;
        }
        let outcome = xlarge_scripts::run_narrow(
            ctx,
            ROBOT_NAME,
            ROBOT_GRANTS
                .iter()
                .map(|grant| (*grant).to_string())
                .collect(),
            ROBOT_SOURCE,
            serde_json::json!({ "action": action, "deal": deal.id }),
        )
        .await;
        match outcome {
            Ok(outcome) if outcome.ended == xlarge_scripts::Ended::Ok => {
                let company = deal_company(handle, &deal.id).await?;
                company::write_company(handle, Some(&company))?;
                handle
                    .guarded(
                        "UPDATE type::record('crm_deal', $id) SET robot_on = $today,
                             version = version + 1
                         WHERE robot_on = NONE
                           AND company_ref = type::record('company', $company);",
                    )
                    .bind("company", company)
                    .bind("id", &deal.id)
                    .bind("today", &day)
                    .run()
                    .await?;
                acted += 1;
            }
            Ok(outcome) => {
                let code = outcome
                    .answer
                    .get("code")
                    .and_then(|code| code.as_str())
                    .unwrap_or("");
                tracing::warn!(
                    deal = %deal.id,
                    action,
                    ended = ?outcome.ended,
                    code,
                    "stage robot did not act"
                );
            }
            Err(err) => {
                tracing::warn!(deal = %deal.id, action, code = %err.code, "stage robot stopped");
            }
        }
    }
    Ok(acted)
}

/// A won or lost deal is not the robot's. The night skips it, and a retry
/// of the action itself writes nothing, including when the mark was never
/// written.
fn still_open(deal: &DealRow) -> Result<()> {
    if deal.state == "active" {
        Ok(())
    } else {
        Err(AppError::new("crm.closed").on_field("state"))
    }
}

pub async fn robot_remind(ctx: &Ctx, asked: DealRef) -> Result<()> {
    let deal = deal_row(ctx.handle(), &asked.deal).await?;
    still_open(&deal)?;
    let person = salesperson_id(ctx.handle(), &deal.id)
        .await?
        .ok_or_else(|| AppError::new("crm.no_salesperson").on_field("salesperson"))?;
    let mut told = Message::to(To::Person(person), "crm.told.deal_due")
        .with(serde_json::json!({ "title": deal.title }))
        .pointing_at("screen:crm.deal");
    told.rule = Some(format!("crm.robot_remind:{}:{}", deal.id, deal.entered_on));
    told.about = Some(deal.id.clone());
    notify::raise(ctx.handle(), told).await?;
    Ok(())
}

pub async fn robot_todo(ctx: &Ctx, asked: DealRef) -> Result<()> {
    let deal = deal_row(ctx.handle(), &asked.deal).await?;
    let company = deal_company(ctx.handle(), &deal.id).await?;
    company::write_company(ctx.handle(), Some(&company))?;
    still_open(&deal)?;
    let person = salesperson_id(ctx.handle(), &deal.id)
        .await?
        .ok_or_else(|| AppError::new("crm.no_salesperson").on_field("salesperson"))?;
    // The stay's own id, not a fresh one: a second night that never saw the
    // mark finds this row and writes nothing.
    let id = stay_id(&deal.id, &deal.entered_on);
    // The job's context has no language: only the door calls with_language.
    // Store the code, and say so. A reader is shown the words in their own
    // language. A to-do a person typed, even these same letters, is not marked.
    let written = ctx
        .handle()
        .guarded(
            "IF !record::exists(type::record('crm_activity', $id)) {
                 CREATE type::record('crm_activity', $id) SET
                     company_ref = type::record('company', $company),
                     deal = type::record('crm_deal', $deal), kind = 'todo',
                     text = $text, by_robot = true, due_on = $today,
                     person = type::record('app_user', $person);
             };",
        )
        .bind("company", company)
        .bind("id", &id)
        .bind("deal", &deal.id)
        .bind("text", "crm.robot.todo_text")
        .bind("today", today(ctx))
        .bind("person", person)
        .run()
        .await;
    match written {
        Ok(_) => pipeline::mirror_saved(ctx, &id).await,
        Err(err) if err.code == "db.duplicate" => Ok(()),
        Err(err) => Err(err),
    }
}

pub async fn robot_quote(ctx: &Ctx, asked: DealRef) -> Result<()> {
    let deal = deal_row(ctx.handle(), &asked.deal).await?;
    still_open(&deal)?;
    let key = stay_id(&deal.id, &deal.entered_on);
    // A quote the win already attached, or this stay's draft already
    // remembered, is left as it is. A previous stay's draft is not this stay.
    if let Some(current) = deal.quote.as_deref()
        && (current == key || !is_stay_quote(&deal.id, current))
    {
        return Ok(());
    }
    if !ctx.workspace_has("sales") {
        return Err(AppError::new("crm.no_sales"));
    }
    // The draft is found by the stay's key, so a crash after it was written
    // and before the deal remembered it does not write a second one.
    if let Some(found) = xlarge_module_sales::published::quote_id(ctx.handle(), &key).await? {
        point_quote(ctx.handle(), &deal.id, &found).await?;
        if let Some(lead) = deal.lead.as_deref() {
            xlarge_platform::utm::copy(ctx.handle(), "lead", lead, "quote", &found).await?;
        }
        return Ok(());
    }
    let person = salesperson_id(ctx.handle(), &deal.id)
        .await?
        .ok_or_else(|| AppError::new("crm.no_salesperson").on_field("salesperson"))?;
    let quote = draft_stay(ctx, &deal, &person, &key).await?;
    if let Some(lead) = deal.lead.as_deref() {
        xlarge_platform::utm::copy(ctx.handle(), "lead", lead, "quote", &quote).await?;
    }
    point_quote(ctx.handle(), &deal.id, &quote).await?;
    Ok(())
}

/// The record id of one stay's robot write: the deal and the day it entered
/// the stage. Letters and digits only, so it can be a record id. The same
/// stay is the same id (design rule 8).
fn stay_id(deal: &str, entered_on: &str) -> String {
    let day: String = entered_on.chars().filter(|c| c.is_ascii_digit()).collect();
    format!("r{deal}{day}")
}

/// Whether `quote` is a draft this deal's robot wrote for some stay.
fn is_stay_quote(deal: &str, quote: &str) -> bool {
    let prefix = format!("r{deal}");
    let Some(day) = quote.strip_prefix(&prefix) else {
        return false;
    };
    day.len() == 8 && day.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::a_sum;

    #[test]
    fn a_sum_of_an_unexpected_kind_names_the_kind_never_the_amount() {
        let err = a_sum(&serde_json::json!(12345.67)).expect_err("a number is not the sum's text");
        assert_eq!(err.code, "action.bad_output");
        assert!(!format!("{err}").contains("12345"), "{err}");
        assert!(
            err.params.values().all(|value| !value.contains("12345")),
            "{:?}",
            err.params
        );
        assert_eq!(err.params.get("kind").map(String::as_str), Some("number"));
    }
}
