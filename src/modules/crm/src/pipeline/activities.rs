// ──────────────────────────── activities ─────────────────────────────

use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::wire::tidy;

use crate::model::{Activity, At, NewActivity};

use super::{
    ACTIVITY_FIELDS, KINDS, a_day, a_worker, activity_people, lead_company, lead_row, person, today,
};

/// Copy one saved activity onto the platform activity, keeping this row.
/// A note is a to-do there: the platform has no note type. A row with nobody
/// to assign is left here. The text is copied as stored, before it is said
/// in the reader's language, so a robot's dictionary code stays a code.
pub(crate) async fn mirror_saved(ctx: &Ctx, id: &str) -> Result<()> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Raw {
        id: String,
        lead: Option<String>,
        deal: Option<String>,
        kind: String,
        text: String,
        due_on: Option<String>,
        person: Option<String>,
        done: bool,
    }
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id,
                 IF lead = NONE THEN NONE ELSE record::id(lead) END AS lead,
                 IF deal = NONE THEN NONE ELSE record::id(deal) END AS deal,
                 kind, text, due_on,
                 IF person = NONE THEN NONE ELSE record::id(person) END AS person,
                 done
             FROM type::record('crm_activity', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Raw> = response.take(0).map_err(AppError::from)?;
    let Some(row) = row.filter(|row| !row.id.is_empty() && !row.text.trim().is_empty()) else {
        return Ok(());
    };
    let type_code = match row.kind.as_str() {
        "call" => "call",
        "meeting" => "meeting",
        "email" => "email",
        "todo" | "note" => "todo",
        _ => return Ok(()),
    };
    let Some(assignee) = row.person.filter(|person| !person.is_empty()) else {
        return Ok(());
    };
    let (table, record) = match (row.lead.as_deref(), row.deal.as_deref()) {
        (Some(lead), None) if !lead.is_empty() => ("crm.lead", lead.to_string()),
        (None, Some(deal)) if !deal.is_empty() => ("crm.deal", deal.to_string()),
        _ => return Ok(()),
    };
    let due = match row
        .due_on
        .as_deref()
        .map(str::trim)
        .filter(|day| !day.is_empty())
    {
        Some(day) if chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok() => day.to_string(),
        _ => today(ctx),
    };
    xlarge_platform::activities::keep(
        ctx,
        xlarge_platform::activities::Keep {
            id: row.id,
            type_code: type_code.into(),
            summary: row.text,
            note: None,
            due_on: due,
            assignee,
            record_table: table.into(),
            record_id: record,
            done: row.done,
        },
    )
    .await?;
    Ok(())
}

async fn mirror_these(ctx: &Ctx, rows: Vec<String>) -> Result<()> {
    for id in rows {
        if !id.is_empty() {
            mirror_saved(ctx, &id).await?;
        }
    }
    Ok(())
}

pub(crate) async fn mirror_lead(ctx: &Ctx, lead: &str) -> Result<()> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Id {
        id: String,
    }
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id FROM crm_activity
             WHERE lead = type::record('crm_lead', $id) AND {READ_IN_REF}"
        ))
        .bind(("id", lead.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Id> = response.take(0).map_err(AppError::from)?;
    mirror_these(ctx, rows.into_iter().map(|row| row.id).collect()).await
}

pub(crate) async fn mirror_deal(ctx: &Ctx, deal: &str) -> Result<()> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Id {
        id: String,
    }
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id FROM crm_activity
             WHERE deal = type::record('crm_deal', $id) AND {READ_IN_REF}"
        ))
        .bind(("id", deal.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Id> = response.take(0).map_err(AppError::from)?;
    mirror_these(ctx, rows.into_iter().map(|row| row.id).collect()).await
}

/// The words a person reads. The robot stored a dictionary code; say it in
/// this language. A to-do a person typed comes back as typed, even when the
/// letters are a code.
pub(crate) fn say_activity(language: &str, activity: &mut Activity) {
    if activity.by_robot {
        activity.text =
            xlarge_platform::i18n::say_from(crate::dictionary, language, &activity.text, &[]);
    }
}

/// Something done or to do about a lead of this workspace's (351), for its
/// salesperson unless another is named.
pub async fn add_activity(ctx: &Ctx, input: NewActivity) -> Result<Activity> {
    let handle = ctx.handle();
    let lead = lead_row(handle, &input.id).await?;
    let company = lead_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    crate::merge::refuse_merged(&lead.id, &lead.merged_into)?;
    let kind = input.kind.trim().to_string();
    if !KINDS.contains(&kind.as_str()) {
        return Err(AppError::new("crm.bad_kind").on_field("kind"));
    }
    let person = match tidy(input.person) {
        Some(email) => Some(a_worker(handle, &email, "person", &company).await?),
        None => match lead.salesperson {
            Some(email) => Some(person(handle, &email, "person").await?),
            None => None,
        },
    };
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('crm_activity', $id) SET
                 company_ref = type::record('company', $company),
                 lead = type::record('crm_lead', $lead), kind = $kind, text = $text,
                 due_on = $due_on ?? NONE,
                 person = IF $person THEN type::record('app_user', $person) ELSE NONE END;",
        )
        .bind("company", company)
        .bind("id", &id)
        .bind("lead", &lead.id)
        .bind("kind", kind)
        .bind("text", input.text.trim())
        .bind("due_on", a_day(input.due_on, "dueOn")?)
        .bind("person", person)
        .run()
        .await?;
    mirror_saved(ctx, &id).await?;
    activity(ctx, &id).await
}

async fn activity(ctx: &Ctx, id: &str) -> Result<Activity> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ACTIVITY_FIELDS} FROM type::record('crm_activity', $id)
             WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Activity> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("crm.no_such_activity"))?;
    activity_people(ctx.handle(), std::slice::from_mut(&mut row)).await?;
    say_activity(ctx.language(), &mut row);
    Ok(row)
}

async fn activity_company(ctx: &Ctx, id: &str) -> Result<String> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_activity', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.no_such_activity"))
}

pub async fn done_activity(ctx: &Ctx, at: At) -> Result<Activity> {
    let company = activity_company(ctx, &at.id).await?;
    company::write_company(ctx.handle(), Some(&company))?;
    ctx.handle()
        .guarded(
            "LET $done = (UPDATE type::record('crm_activity', $id) SET done = true,
                 done_at = time::now(), version = version + 1
             WHERE version = $version AND done = false
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($done) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .run()
        .await?;
    mirror_saved(ctx, &at.id).await?;
    activity(ctx, &at.id).await
}

/// The activities due today and not done, each told to its person once: the
/// morning's run. This reads `crm_activity` only. A copy on the platform
/// activity is the same work and must not ring the bell a second time.
pub async fn due_today(ctx: &Ctx) -> Result<usize> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Due {
        id: String,
        about: String,
        screen: String,
        title: String,
        text: String,
        person: String,
    }
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, text, record::id(person) AS person,
                 IF lead = NONE THEN record::id(deal) ELSE record::id(lead) END AS about,
                 IF lead = NONE THEN deal.title ELSE lead.title END AS title,
                 IF lead = NONE THEN 'screen:crm.deal' ELSE 'screen:crm.lead' END AS screen
             FROM crm_activity
             WHERE due_on = $today AND done = false AND person != NONE
                 AND (lead != NONE OR deal != NONE)
                 AND (lead = NONE OR lead.merged_into = NONE)
                 AND {READ_IN_REF}"
        ))
        .bind(("today", today(ctx)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let due: Vec<Due> = response.take(0).map_err(AppError::from)?;
    for activity in &due {
        let mut told = Message::to(To::Person(activity.person.clone()), "crm.told.activity_due")
            .with(serde_json::json!({ "lead": activity.title, "text": activity.text }))
            .pointing_at(&activity.screen);
        told.rule = Some(format!("crm.activity_due:{}", activity.id));
        told.about = Some(activity.about.clone());
        notify::raise(handle, told).await?;
    }
    Ok(due.len())
}
