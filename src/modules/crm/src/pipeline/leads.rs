// ────────────────────────────── leads ────────────────────────────────

use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{Activity, At, Lead, LeadChange, LeadFilter, LeadRow, Losing, Moving, NewLead};

use super::{
    ACTIVITY_FIELDS, LEAD_FIELDS, a_day, a_likelihood, a_partner, a_priority, a_referred, a_source,
    a_worker, a_worth, activity_people, first_stage, lead_people, mirror_lead, reasons,
    say_activity, stage, stage_company, today,
};

pub async fn lead_row(handle: &Handle, id: &str) -> Result<LeadRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LEAD_FIELDS} FROM type::record('crm_lead', $id)
             WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<LeadRow> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("crm.no_such_lead"))?;
    lead_people(handle, std::slice::from_mut(&mut row)).await?;
    Ok(row)
}

pub(crate) async fn lead_company(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_lead', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.no_such_lead"))
}

fn has_sales(ctx: &Ctx) -> bool {
    ctx.workspace_has("sales")
}

pub async fn lead(ctx: &Ctx, id: &str) -> Result<Lead> {
    let handle = ctx.handle();
    let row = lead_row(handle, id).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ACTIVITY_FIELDS}, created_at FROM crm_activity
             WHERE lead = type::record('crm_lead', $id) AND {READ_IN_REF}
             ORDER BY done, due_on, created_at"
        ))
        .bind(("id", row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut activities: Vec<Activity> = response.take(0).map_err(AppError::from)?;
    activity_people(handle, &mut activities).await?;
    mirror_lead(ctx, &row.id).await?;
    for activity in &mut activities {
        say_activity(ctx.language(), activity);
    }
    let score = predicted_score(&row.source, &closed_by_source(handle).await?);
    let tags = crate::merge::tag_names(handle, &row.id).await?;
    let open = row.merged_into.is_none();
    Ok(Lead {
        active: row.state == "active" && open,
        won: row.state == "won" && open,
        decided: row.state != "active" && open,
        needs_partner: open && row.state == "won" && row.partner.is_none(),
        quotable: open && has_sales(ctx) && row.state == "won" && row.partner.is_some(),
        score,
        tags,
        activities,
        row,
    })
}

/// How often leads of `source` were won, among those already won or lost, as
/// a whole percent (1 won and 2 lost is 33). The workspace's own rate when
/// this source has none decided. None when the workspace has none decided
/// either. Nothing is stored (spec 178).
pub(crate) fn predicted_score(source: &str, closed: &[(String, String, i64)]) -> Option<i64> {
    let mut same_won = 0i64;
    let mut same_lost = 0i64;
    let mut all_won = 0i64;
    let mut all_lost = 0i64;
    for (state, from, count) in closed {
        if state == "won" {
            all_won += count;
            if from == source {
                same_won += count;
            }
        } else if state == "lost" {
            all_lost += count;
            if from == source {
                same_lost += count;
            }
        }
    }
    let (won, decided) = if same_won + same_lost > 0 {
        (same_won, same_won + same_lost)
    } else if all_won + all_lost > 0 {
        (all_won, all_won + all_lost)
    } else {
        return None;
    };
    Some(won.saturating_mul(100) / decided)
}

/// Won and lost leads, counted by state and source. An empty workspace is an
/// empty list, which is no score.
async fn closed_by_source(handle: &Handle) -> Result<Vec<(String, String, i64)>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT state, source, count() AS n FROM crm_lead
             WHERE state IN ['won', 'lost'] AND merged_into = NONE AND {READ_IN_REF}
             GROUP BY state, source"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mut closed = Vec::new();
    for row in rows {
        let Some(state) = row["state"].as_str() else {
            continue;
        };
        let Some(source) = row["source"].as_str() else {
            continue;
        };
        closed.push((state.to_string(), source.to_string(), count_of(&row["n"])));
    }
    Ok(closed)
}

fn count_of(value: &serde_json::Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|n| i64::try_from(n).ok()))
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0)
}

pub async fn leads(ctx: &Ctx, page: Page, filter: LeadFilter) -> Result<Listing<LeadRow>> {
    let mut conditions: Vec<&'static str> = vec!["merged_into = NONE"];
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    conditions.push(READ_IN_REF);
    if let Some(state) = tidy(filter.state) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(stage) = tidy(filter.stage) {
        conditions.push("stage = type::record('crm_stage', $stage)");
        binds.push(("stage", serde_json::json!(stage)));
    }
    if let Some(priority) = a_priority(filter.priority)? {
        conditions.push("priority = $priority");
        binds.push(("priority", serde_json::json!(priority)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(title) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(company ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    let mut listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "crm_lead",
            fields: LEAD_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &LeadRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    lead_people(ctx.handle(), &mut listing.rows).await?;
    Ok(listing)
}

/// A partner's leads, newest first, for the partner's screen.
pub async fn of_partner(handle: &Handle, partner: &str) -> Result<serde_json::Value> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LEAD_FIELDS} FROM crm_lead
             WHERE partner = type::record('partner', $partner) AND merged_into = NONE
               AND {READ_IN_REF}
             ORDER BY id DESC LIMIT 50"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<LeadRow> = response.take(0).map_err(AppError::from)?;
    lead_people(handle, &mut rows).await?;
    Ok(serde_json::json!({ "any": !rows.is_empty(), "items": rows }))
}

/// A lead, active, in the first stage unless another is named (352, 370),
/// worth nought and unlikely unless somebody said (367).
pub async fn create(ctx: &Ctx, input: NewLead) -> Result<LeadRow> {
    create_under(ctx, &ids::new_id(), input).await
}

/// The same lead, written under an id the caller drew: an inbound letter's,
/// the same on every try, so a letter read again opens no second lead.
pub async fn create_under(ctx: &Ctx, id: &str, input: NewLead) -> Result<LeadRow> {
    let handle = ctx.handle();
    let company = company::write_company(handle, None)?;
    let stage = match tidy(input.stage) {
        Some(stage) => stage,
        None => first_stage(handle)
            .await?
            .ok_or_else(|| AppError::new("crm.no_stage").on_field("stage"))?,
    };
    if stage_company(handle, &stage).await? != company {
        return Err(AppError::not_found("crm.no_such_stage").on_field("stage"));
    }
    let partner = tidy(input.partner);
    if let Some(partner) = &partner {
        a_partner(handle, partner).await?;
    }
    let salesperson = match tidy(input.salesperson) {
        Some(email) => a_worker(handle, &email, "salesperson", &company).await?,
        None => ctx.principal().user.clone(),
    };
    handle
        .guarded(
            "CREATE type::record('crm_lead', $id) SET
                 company_ref = type::record('company', $company_ref),
                 title = $title, company = $company ?? NONE, contact = $contact ?? NONE,
                 email = $email ?? NONE, phone = $phone ?? NONE, source = $source ?? 'manual',
                 salesperson = type::record('app_user', $salesperson),
                 worth = IF $worth THEN <decimal>$worth ELSE 0dec END,
                 likelihood = $likelihood ?? 0, priority = $priority ?? 'low',
                 referred_by = $referred ?? NONE, closes_on = $closes_on ?? NONE,
                 note = $note ?? NONE,
                 partner = IF $partner THEN type::record('partner', $partner) ELSE NONE END,
                 stage = type::record('crm_stage', $stage),
                 created_at = <datetime>$now, updated_at = <datetime>$now;",
        )
        .bind("company_ref", company)
        .bind("id", id)
        .bind("title", input.title.trim())
        .bind("company", tidy(input.company))
        .bind("contact", tidy(input.contact))
        .bind("email", tidy(input.email))
        .bind("phone", xlarge_platform::phone::kept(input.phone)?)
        .bind("source", a_source(input.source)?)
        .bind("salesperson", salesperson)
        .bind(
            "worth",
            a_worth(input.worth)?.map(|worth| worth.to_string()),
        )
        .bind("likelihood", a_likelihood(input.likelihood)?)
        .bind("priority", a_priority(input.priority)?)
        .bind("referred", a_referred(input.referred_by)?)
        .bind("closes_on", a_day(input.closes_on, "closesOn")?)
        .bind("note", tidy(input.note))
        .bind("partner", partner)
        .bind("stage", stage)
        .bind("now", ctx.now())
        .run()
        .await?;
    lead_row(handle, id).await
}

/// A lead's card, changed where it is read: only the fields named.
pub async fn update(ctx: &Ctx, change: LeadChange) -> Result<LeadRow> {
    let handle = ctx.handle();
    let before = lead_row(handle, &change.id).await?;
    let company = lead_company(handle, &change.id).await?;
    company::write_company(handle, Some(&company))?;
    crate::merge::refuse_merged(&before.id, &before.merged_into)?;
    let partner = change.partner.map(tidy);
    if let Some(Some(partner)) = &partner {
        a_partner(handle, partner).await?;
    }
    let salesperson = match change.salesperson.map(tidy) {
        Some(Some(email)) => Some(Some(
            a_worker(handle, &email, "salesperson", &company).await?,
        )),
        Some(None) => Some(None),
        None => None,
    };
    let closes_on = match change.closes_on {
        Some(day) => Some(a_day(day, "closesOn")?),
        None => None,
    };
    let referred = match change.referred_by {
        Some(name) => Some(a_referred(name)?),
        None => None,
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('crm_lead', $id) SET
                 title = $title ?? title,
                 company = IF $set_company THEN $company ?? NONE ELSE company END,
                 contact = IF $set_contact THEN $contact ?? NONE ELSE contact END,
                 email = IF $set_email THEN $email ?? NONE ELSE email END,
                 phone = IF $set_phone THEN $phone ?? NONE ELSE phone END,
                 source = $source ?? source,
                 salesperson = IF $set_salesperson = false THEN salesperson
                     ELSE IF $salesperson THEN type::record('app_user', $salesperson) ELSE NONE END,
                 worth = IF $worth THEN <decimal>$worth ELSE worth END,
                 likelihood = $likelihood ?? likelihood,
                 priority = $priority ?? priority,
                 referred_by = IF $set_referred THEN $referred ?? NONE ELSE referred_by END,
                 closes_on = IF $set_closes_on THEN $closes_on ?? NONE ELSE closes_on END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 partner = IF $set_partner = false THEN partner
                     ELSE IF $partner THEN type::record('partner', $partner) ELSE NONE END,
                 updated_at = <datetime>$now,
                 version = version + 1
             WHERE version = $version AND merged_into = NONE
               AND company_ref = type::record('company', $company_ref)
             RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company_ref", company)
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("title", tidy(change.title))
        .bind("set_company", change.company.is_some())
        .bind("company", tidy(change.company.flatten()))
        .bind("set_contact", change.contact.is_some())
        .bind("contact", tidy(change.contact.flatten()))
        .bind("set_email", change.email.is_some())
        .bind("email", tidy(change.email.flatten()))
        .bind("set_phone", change.phone.is_some())
        .bind(
            "phone",
            xlarge_platform::phone::kept(change.phone.flatten())?,
        )
        .bind("source", a_source(change.source)?)
        .bind("set_salesperson", salesperson.is_some())
        .bind("salesperson", salesperson.flatten())
        .bind("worth", a_worth(change.worth)?.map(|worth| worth.to_string()))
        .bind("likelihood", a_likelihood(change.likelihood)?)
        .bind("priority", a_priority(change.priority)?)
        .bind("set_referred", referred.is_some())
        .bind("referred", referred.flatten())
        .bind("set_closes_on", closes_on.is_some())
        .bind("closes_on", closes_on.flatten())
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("set_partner", partner.is_some())
        .bind("partner", partner.flatten())
        .bind("now", ctx.now())
        .run()
        .await?;
    lead_row(handle, &change.id).await
}

/// Into another stage of this workspace's, while active (365).
pub async fn move_to(ctx: &Ctx, input: Moving) -> Result<LeadRow> {
    let handle = ctx.handle();
    let before = lead_row(handle, &input.id).await?;
    let company = lead_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    crate::merge::refuse_merged(&before.id, &before.merged_into)?;
    stage(handle, &input.stage).await?;
    if stage_company(handle, &input.stage).await? != company {
        return Err(AppError::not_found("crm.no_such_stage").on_field("stage"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_lead', $id) SET
                 stage = type::record('crm_stage', $stage),
                 updated_at = <datetime>$now, version = version + 1
             WHERE version = $version AND state = 'active' AND merged_into = NONE
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("stage", &input.stage)
        .bind("now", ctx.now())
        .run()
        .await?;
    lead_row(handle, &input.id).await
}

async fn decide(
    ctx: &Ctx,
    at: &At,
    to: &str,
    reason: Option<String>,
    note: Option<String>,
    pipeline: Option<String>,
) -> Result<LeadRow> {
    let handle = ctx.handle();
    let before = lead_row(handle, &at.id).await?;
    let company = lead_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    crate::merge::refuse_merged(&before.id, &before.merged_into)?;
    if before.version != at.version {
        return Err(AppError::new("crm.stale")
            .with("id", &at.id)
            .on_field("version"));
    }
    handle
        .guarded(
            "IF $reason AND type::record('crm_reason', $reason).company_ref != type::record('company', $company) {
                 THROW '{\"code\":\"crm.no_such_reason\",\"field\":\"reason\"}'
             };
             IF $pipeline AND type::record('crm_pipeline', $pipeline).company_ref != type::record('company', $company) {
                 THROW '{\"code\":\"crm.no_such_pipeline\",\"field\":\"pipeline\"}'
             };
             LET $moved = (UPDATE type::record('crm_lead', $id) SET state = $to,
                 lost_reason = IF $to = 'lost' AND $reason THEN type::record('crm_reason', $reason) ELSE NONE END,
                 lost_note = IF $to = 'lost' THEN $note ?? NONE ELSE NONE END,
                 decided_on = IF $to = 'active' THEN NONE ELSE $today END,
                 won_pipeline = IF $to = 'won' AND $pipeline != NONE
                     THEN type::record('crm_pipeline', $pipeline) ELSE won_pipeline END,
                 updated_at = <datetime>$now,
                 version = version + 1
             WHERE version = $version AND merged_into = NONE
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("to", to)
        .bind("reason", reason)
        .bind("note", note)
        .bind("today", today(ctx))
        .bind("pipeline", pipeline)
        .bind("now", ctx.now())
        .run()
        .await?;
    lead_row(handle, &at.id).await
}

pub async fn win(ctx: &Ctx, input: crate::model::Winning) -> Result<LeadRow> {
    let pipeline = match tidy(input.pipeline) {
        Some(id) => {
            crate::deals::require_pipeline(ctx.handle(), &id).await?;
            id
        }
        None => crate::deals::sales_id(ctx.handle()).await?,
    };
    let at = At {
        id: input.id,
        version: input.version,
    };
    // The win and the deal are two writes. If the deal write failed, the
    // lead is already won and the version the person holds is stale. That
    // retry still opens the deal. A stale lead that is not won stays stale.
    let lead = match decide(ctx, &at, "won", None, None, Some(pipeline.clone())).await {
        Ok(lead) => lead,
        Err(err) if err.code == "crm.stale" => {
            let current = lead_row(ctx.handle(), &at.id).await?;
            if current.state != "won" {
                return Err(err);
            }
            current
        }
        Err(err) => return Err(err),
    };
    if lead.partner.is_some() {
        crate::deals::from_lead(ctx, &lead.id, Some(&pipeline)).await?;
    }
    lead_row(ctx.handle(), &lead.id).await
}

/// Lost, with one of the reasons or words of its own.
pub async fn lose(ctx: &Ctx, input: Losing) -> Result<LeadRow> {
    let reason = tidy(input.reason);
    if let Some(reason) = &reason
        && !reasons(ctx.handle())
            .await?
            .iter()
            .any(|known| known.id == *reason)
    {
        return Err(AppError::not_found("crm.no_such_reason").on_field("reason"));
    }
    let note = tidy(input.note);
    if reason.is_none() && note.is_none() {
        return Err(AppError::new("crm.reason_needed").on_field("reason"));
    }
    decide(
        ctx,
        &At {
            id: input.id,
            version: input.version,
        },
        "lost",
        reason,
        note,
        None,
    )
    .await
}

/// Back to active, in the stage it was in.
pub async fn reopen(ctx: &Ctx, at: At) -> Result<LeadRow> {
    decide(ctx, &at, "active", None, None, None).await
}

/// A won lead with no partner made one: its company, or its contact, with its
/// address and phone; the lead then names it.
pub async fn make_partner(ctx: &Ctx, at: At) -> Result<LeadRow> {
    let handle = ctx.handle();
    let lead = lead_row(handle, &at.id).await?;
    let company = lead_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    crate::merge::refuse_merged(&lead.id, &lead.merged_into)?;
    if lead.version != at.version {
        return Err(AppError::new("crm.stale")
            .with("id", &at.id)
            .on_field("version"));
    }
    if lead.state != "won" {
        return Err(AppError::new("crm.not_won").on_field("state"));
    }
    if lead.partner.is_some() {
        return Err(AppError::new("crm.has_a_partner").on_field("partner"));
    }
    let name = lead
        .company
        .clone()
        .or(lead.contact.clone())
        .unwrap_or_else(|| lead.title.clone());
    let partner = xlarge_module_partners::published::new_customer(
        handle,
        &name,
        lead.email.clone(),
        lead.phone.clone(),
    )
    .await?;
    handle
        .guarded(
            "LET $named = (UPDATE type::record('crm_lead', $id) SET
                 partner = type::record('partner', $partner),
                 updated_at = <datetime>$now, version = version + 1
             WHERE version = $version AND partner = NONE AND merged_into = NONE
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($named) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("partner", &partner)
        .bind("now", ctx.now())
        .run()
        .await?;
    // The deal, and a quote draft where sales is on. One per lead.
    crate::deals::from_lead(ctx, &at.id, None).await?;
    lead_row(handle, &at.id).await
}

/// A quote draft for a won lead's partner, where the workspace has sales.
/// The lead names the draft, so a second call writes nothing.
pub async fn quote(ctx: &Ctx, at: At) -> Result<String> {
    if !has_sales(ctx) {
        return Err(AppError::new("crm.no_sales"));
    }
    let lead = lead_row(ctx.handle(), &at.id).await?;
    let company = lead_company(ctx.handle(), &at.id).await?;
    crate::merge::refuse_merged(&lead.id, &lead.merged_into)?;
    if lead.version != at.version {
        return Err(AppError::new("crm.stale")
            .with("id", &at.id)
            .on_field("version"));
    }
    if lead.state != "won" {
        return Err(AppError::new("crm.not_won").on_field("state"));
    }
    let partner = lead
        .partner
        .ok_or_else(|| AppError::new("crm.no_partner").on_field("partner"))?;
    let quote = xlarge_module_sales::published::draft_quote_by_key(
        ctx,
        &partner,
        Some(lead.title),
        &ctx.principal().user,
        &crate::deals::lead_quote_key(&lead.id),
        &company,
    )
    .await?;
    xlarge_platform::utm::copy(ctx.handle(), "lead", &at.id, "quote", &quote).await?;
    Ok(quote)
}
