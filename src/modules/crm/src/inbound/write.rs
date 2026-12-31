use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};

use crate::pipeline;

use super::place::Place;
use super::wire::{Incoming, MOST_NAME};

/// A number already on the lead, typed by a person, is left as it is. The
/// thread still keeps the digits that arrived.
pub(super) async fn write_message(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    place: &Place,
) -> Result<String> {
    company::write_company(handle, Some(company))?;
    if place.create_lead {
        return write_new_lead(handle, company, message, place).await;
    }
    let lead = place
        .lead
        .clone()
        .ok_or_else(|| AppError::internal("crm.whatsapp_unreadable"))?;
    if place.thread.is_none() {
        write_new_thread(handle, company, message, &lead, place).await?;
    } else {
        let thread = place
            .thread
            .clone()
            .ok_or_else(|| AppError::internal("crm.whatsapp_unreadable"))?;
        write_on_thread(handle, company, message, &thread, &lead, place).await?;
    }
    Ok(lead)
}

async fn write_new_lead(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    place: &Place,
) -> Result<String> {
    company::write_company(handle, Some(company))?;
    let stage = pipeline::first_stage_in(handle, company)
        .await?
        .ok_or_else(|| AppError::new("crm.no_stage").on_field("stage"))?;
    let lead = ids::new_id();
    let title = title_of(&message.profile_name, &message.phone, &message.user_id);
    if title.is_empty() {
        return Err(AppError::internal("crm.whatsapp_unreadable"));
    }
    handle
        .guarded(
            "LET $have = array::len(SELECT id FROM crm_whatsapp_message
                 WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1);
             IF $have > 0 { THROW '{\"code\":\"crm.whatsapp_kept\"}' };
             CREATE type::record('crm_lead', $lead) SET
                 company_ref = type::record('company', $company),
                 title = $title,
                 contact = $profile_name ?? NONE,
                 phone = $phone ?? NONE,
                 source = 'whatsapp',
                 stage = type::record('crm_stage', $stage),
                 partner = IF $partner THEN type::record('partner', $partner) ELSE NONE END;
             IF $deal {
                 UPDATE type::record('crm_deal', $deal) SET
                     lead = type::record('crm_lead', $lead),
                     version = version + 1
                 WHERE lead = NONE AND company_ref = type::record('company', $company);
             };
             CREATE type::record('crm_whatsapp_thread', $thread) SET
                 company_ref = type::record('company', $company),
                 user_id = $user_id ?? NONE,
                 phone = $phone ?? NONE,
                 profile_name = $profile_name ?? NONE,
                 lead = type::record('crm_lead', $lead);
             CREATE crm_whatsapp_message SET
                 company_ref = type::record('company', $company),
                 meta_id = $meta_id,
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 kind = $kind,
                 body = $body ?? NONE,
                 arrived_at = type::datetime($arrived);",
        )
        .bind("company", company)
        .bind("meta_id", &message.meta_id)
        .bind("lead", &lead)
        .bind("title", &title)
        .bind("profile_name", &message.profile_name)
        .bind("phone", &message.phone)
        .bind("stage", &stage)
        .bind("partner", &place.partner)
        .bind("deal", &place.deal)
        .bind("thread", ids::new_id())
        .bind("user_id", &message.user_id)
        .bind("kind", &message.kind)
        .bind("body", &message.body)
        .bind("arrived", &message.arrived)
        .run()
        .await?;
    // After the lead is kept. The platform owns the bell, so this is not a
    // write of its table from here. The same rule about the same lead arrives
    // once. A failure answers 503 and Meta calls again; the message is then
    // already kept, and the bell is raised here only for a lead just opened.
    if place.tell {
        notify::raise(
            handle,
            Message::to(To::Role(Role::Manager), "crm.told.whatsapp")
                .with(serde_json::json!({ "title": title }))
                .pointing_at("screen:crm.lead")
                .in_company(company)
                .once_about("crm.whatsapp", lead.clone()),
        )
        .await?;
    }
    Ok(lead)
}

async fn write_new_thread(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    lead: &str,
    place: &Place,
) -> Result<()> {
    company::write_company(handle, Some(company))?;
    handle
        .guarded(
            "LET $have = array::len(SELECT id FROM crm_whatsapp_message
                 WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1);
             IF $have > 0 { THROW '{\"code\":\"crm.whatsapp_kept\"}' };
             CREATE type::record('crm_whatsapp_thread', $thread) SET
                 company_ref = type::record('company', $company),
                 user_id = $user_id ?? NONE,
                 phone = $phone ?? NONE,
                 profile_name = $profile_name ?? NONE,
                 lead = type::record('crm_lead', $lead);
             UPDATE type::record('crm_lead', $lead) SET
                 phone = IF phone = NONE OR phone = '' THEN $phone ELSE phone END,
                 contact = IF contact = NONE OR contact = '' THEN $profile_name ELSE contact END,
                 version = version + 1
             WHERE company_ref = type::record('company', $company)
               AND (($fill_lead_phone AND (phone = NONE OR phone = ''))
                OR ($fill_lead_name AND (contact = NONE OR contact = '')));
             CREATE crm_whatsapp_message SET
                 company_ref = type::record('company', $company),
                 meta_id = $meta_id,
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 kind = $kind,
                 body = $body ?? NONE,
                 arrived_at = type::datetime($arrived);",
        )
        .bind("company", company)
        .bind("meta_id", &message.meta_id)
        .bind("thread", ids::new_id())
        .bind("user_id", &message.user_id)
        .bind("phone", &message.phone)
        .bind("profile_name", &message.profile_name)
        .bind("lead", lead.to_string())
        .bind("fill_lead_phone", place.fill_lead_phone)
        .bind("fill_lead_name", place.fill_lead_name)
        .bind("kind", &message.kind)
        .bind("body", &message.body)
        .bind("arrived", &message.arrived)
        .run()
        .await?;
    Ok(())
}

async fn write_on_thread(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    thread: &str,
    lead: &str,
    place: &Place,
) -> Result<()> {
    company::write_company(handle, Some(company))?;
    handle
        .guarded(
            "LET $have = array::len(SELECT id FROM crm_whatsapp_message
                 WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1);
             IF $have > 0 { THROW '{\"code\":\"crm.whatsapp_kept\"}' };
             UPDATE type::record('crm_whatsapp_thread', $thread) SET
                 phone = IF phone = NONE THEN $phone ELSE phone END,
                 user_id = IF user_id = NONE THEN $user_id ELSE user_id END,
                 profile_name = IF profile_name = NONE THEN $profile_name ELSE profile_name END,
                 version = version + 1
             WHERE company_ref = type::record('company', $company)
               AND (($fill_phone AND phone = NONE)
                OR ($fill_user AND user_id = NONE)
                OR ($fill_name AND profile_name = NONE));
             UPDATE type::record('crm_lead', $lead) SET
                 phone = IF phone = NONE OR phone = '' THEN $phone ELSE phone END,
                 contact = IF contact = NONE OR contact = '' THEN $profile_name ELSE contact END,
                 version = version + 1
             WHERE company_ref = type::record('company', $company)
               AND (($fill_lead_phone AND (phone = NONE OR phone = ''))
                OR ($fill_lead_name AND (contact = NONE OR contact = '')));
             CREATE crm_whatsapp_message SET
                 company_ref = type::record('company', $company),
                 meta_id = $meta_id,
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 kind = $kind,
                 body = $body ?? NONE,
                 arrived_at = type::datetime($arrived);",
        )
        .bind("company", company)
        .bind("meta_id", &message.meta_id)
        .bind("thread", thread.to_string())
        .bind("lead", lead.to_string())
        .bind("phone", &message.phone)
        .bind("user_id", &message.user_id)
        .bind("profile_name", &message.profile_name)
        .bind("fill_phone", place.fill_phone)
        .bind("fill_user", place.fill_user)
        .bind("fill_name", place.fill_name)
        .bind("fill_lead_phone", place.fill_lead_phone)
        .bind("fill_lead_name", place.fill_lead_name)
        .bind("kind", &message.kind)
        .bind("body", &message.body)
        .bind("arrived", &message.arrived)
        .run()
        .await?;
    Ok(())
}

fn title_of(name: &Option<String>, phone: &Option<String>, user_id: &Option<String>) -> String {
    for text in [name, phone, user_id].into_iter().flatten() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.chars().take(MOST_NAME).collect();
        }
    }
    String::new()
}
