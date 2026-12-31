// ──────────────────────────── the form ───────────────────────────────

use serde::Deserialize;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{Form, FormChange, Inquiry, Person};

use super::{current_company, first_stage, form_id, today};

pub async fn form(handle: &Handle) -> Result<Form> {
    let company = current_company(handle);
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, open, sentence, ask_phone, ask_company, ask_message,
                 version
             FROM crm_form
             WHERE company_ref = type::record('company', $company) AND {READ_IN_REF}
             ORDER BY id LIMIT 1"
        ))
        .bind(("company", company.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Form> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(Form {
        id: form_id(&company),
        open: false,
        sentence: None,
        ask_phone: true,
        ask_company: true,
        ask_message: true,
        version: 0,
    }))
}

pub async fn set_form(handle: &Handle, change: FormChange) -> Result<Form> {
    let company = company::write_company(handle, None)?;
    let form_id = form_id(&company);
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM crm_form
                 WHERE company_ref = type::record('company', $company)) = 0 {
                 CREATE type::record('crm_form', $form_id)
                     SET company_ref = type::record('company', $company);
             };
             LET $set = (UPDATE type::record('crm_form', $form_id) SET
                 open = $open ?? open,
                 sentence = IF $set_sentence THEN $sentence ?? NONE ELSE sentence END,
                 ask_phone = $ask_phone ?? ask_phone,
                 ask_company = $ask_company ?? ask_company,
                 ask_message = $ask_message ?? ask_message,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($set) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("form_id", form_id)
        .bind("version", change.version)
        .bind("open", change.open)
        .bind("set_sentence", change.sentence.is_some())
        .bind("sentence", tidy(change.sentence.flatten()))
        .bind("ask_phone", change.ask_phone)
        .bind("ask_company", change.ask_company)
        .bind("ask_message", change.ask_message)
        .run()
        .await?;
    form(handle).await
}

/// What a visitor sent through the website's form, kept as a lead in the
/// first stage with the source "website", the managers told. Nothing is kept
/// where the form is switched off, and none where no stage is sown (368);
/// two hundred a day per company at most, counted in the statement that
/// keeps it. Once that statement has kept the lead, a notice that fails
/// still answers its id: the visitor is told it was kept.
pub async fn inquiry(ctx: &Ctx, sent: Inquiry) -> Result<Option<String>> {
    let handle = ctx.handle();
    let company_ref = company::write_company(handle, None)?;
    if !form(handle).await?.open {
        return Err(AppError::not_found("crm.form_closed"));
    }
    let Some(stage) = first_stage(handle).await? else {
        return Ok(None);
    };
    let name = sent.name.trim().to_string();
    let email = sent.email.trim().to_string();
    if name.is_empty() || name.len() > 200 {
        return Err(AppError::new("crm.form_name").on_field("name"));
    }
    if !email.contains('@') || email.len() > 254 {
        return Err(AppError::new("crm.form_email").on_field("email"));
    }
    let company = tidy(sent.company).map(|text| text.chars().take(200).collect::<String>());
    let title = company.clone().unwrap_or_else(|| name.clone());
    let marked = xlarge_platform::utm::capture(sent.source, sent.medium, sent.campaign)?;
    let id = ids::new_id();
    handle
        .guarded(
            "LET $day_id = $company_ref + ':' + $today;
             LET $had = type::record('crm_form_day', $day_id).taken ?? 0;
             IF $had >= 200 { THROW '{\"code\":\"crm.form_full\"}' };
             UPSERT type::record('crm_form_day', $day_id)
                 SET company_ref = type::record('company', $company_ref), taken = $had + 1;
             CREATE type::record('crm_lead', $id) SET
                 company_ref = type::record('company', $company_ref),
                 title = $title, company = $company ?? NONE,
                 contact = $name, email = $email, phone = $phone ?? NONE,
                 message = $message ?? NONE, source = 'website',
                 stage = type::record('crm_stage', $stage),
                 created_at = <datetime>$now, updated_at = <datetime>$now;",
        )
        .bind("company_ref", &company_ref)
        .bind("id", &id)
        .bind("today", today(ctx))
        .bind("title", title.chars().take(200).collect::<String>())
        .bind("company", company)
        .bind("name", name)
        .bind("email", email)
        .bind("phone", xlarge_platform::phone::kept(sent.phone)?)
        .bind(
            "message",
            tidy(sent.message).map(|text| text.chars().take(4000).collect::<String>()),
        )
        .bind("stage", stage)
        .bind("now", ctx.now())
        .run()
        .await?;
    if !marked.is_empty() {
        xlarge_platform::utm::remember(handle, "lead", &id, marked).await?;
    }
    // The company's managers, and the owner, who reads what the managers are
    // told.
    let mut told = Message::to(To::Role(Role::Manager), "crm.told.inquiry")
        .with(serde_json::json!({ "title": title }))
        .pointing_at("screen:crm.lead")
        .in_company(company_ref);
    told.rule = Some("crm.inquiry".into());
    told.about = Some(id.clone());
    // The lead and the day's count are already stored. A notice that fails
    // must not tell the visitor the inquiry was lost: they would send it again.
    if let Err(err) = notify::raise(handle, told).await {
        tracing::warn!(code = %err.code, "an inquiry was kept and its notice was not raised");
    }
    Ok(Some(id))
}

/// Whose work the picker is for: a lead's, or an activity plan's.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkOf {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
}

/// Who may own a lead or an activity, for a picker: the people of its company,
/// or with none named, of the one being worked in.
pub async fn people(handle: &Handle, page: &Page, work: WorkOf) -> Result<Listing<Person>> {
    let company = match (work.plan, work.id) {
        _ if !company::several(handle) => None,
        (Some(plan), _) => Some(crate::plans::activity_plan_company(handle, &plan).await?),
        (None, Some(id)) => Some(super::lead_company(handle, &id).await?),
        (None, None) => None,
    };
    let listing =
        xlarge_platform::identity::people_for_work_in(handle, page, company.as_deref()).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Person {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}
