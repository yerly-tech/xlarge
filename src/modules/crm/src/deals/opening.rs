use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{DealRow, NewDeal};
use crate::pipeline;

use super::pipeline_company;
use super::pipelines::{first_of, require_pipeline, sales_id, today};
use super::reading::{deal_company, deal_row, salesperson_id, shown_row};

fn an_amount(given: Option<Decimal>) -> Result<Option<Decimal>> {
    match given {
        Some(n) if n < Decimal::ZERO => Err(AppError::new("crm.bad_amount").on_field("amount")),
        other => Ok(other),
    }
}

async fn a_customer(handle: &Handle, partner: &str) -> Result<()> {
    match xlarge_module_partners::published::kind_of(handle, partner).await? {
        Some(kind) if kind == "customer" || kind == "both" => Ok(()),
        Some(_) => Err(AppError::new("crm.not_a_customer").on_field("partner")),
        None => Err(AppError::not_found("crm.no_such_partner").on_field("partner")),
    }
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
        Some(email) => {
            let company = company::write_company(handle, None)?;
            Some(pipeline::a_worker(handle, &email, "salesperson", &company).await?)
        }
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
    shown_row(ctx, &id).await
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
pub(super) async fn point_quote(handle: &Handle, deal: &str, quote: &str) -> Result<()> {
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

pub(super) async fn draft_stay(ctx: &Ctx, deal: &DealRow, by: &str, key: &str) -> Result<String> {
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

fn writes_quotes(ctx: &Ctx) -> bool {
    ctx.workspace_has("sales") && !ctx.is_read_only("sales")
}

/// The one deal a won lead opens, in the pipeline picked (Sales when none),
/// and a quote draft when the workspace has sales to write it in. A second
/// call keeps that deal and does not open a second draft: it opens the first,
/// where sales was missing or read-only the time before.
pub async fn from_lead(ctx: &Ctx, lead_id: &str, pipeline: Option<&str>) -> Result<String> {
    let handle = ctx.handle();
    if let Some(existing) = deal_for_lead(handle, lead_id).await? {
        let deal = deal_row(handle, &existing).await?;
        if deal.quote.is_none() && writes_quotes(ctx) {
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
    if writes_quotes(ctx) {
        let deal = deal_row(handle, &id).await?;
        let by = salesperson.unwrap_or_else(|| ctx.principal().user.clone());
        let quote = draft_stay(ctx, &deal, &by, &lead_quote_key(lead_id)).await?;
        xlarge_platform::utm::copy(handle, "lead", lead_id, "quote", &quote).await?;
        remember_quote(handle, &id, deal.version, &quote).await?;
    }
    Ok(id)
}
