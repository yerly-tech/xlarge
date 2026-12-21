use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

#[derive(Debug, Deserialize, SurrealValue)]
struct ThreadRow {
    id: String,
    user_id: Option<String>,
    phone: Option<String>,
    profile_name: Option<String>,
    lead: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct LeadBits {
    phone: Option<String>,
    contact: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct IdPhone {
    id: String,
    phone: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct DealHit {
    id: String,
    phone: Option<String>,
    lead: Option<String>,
    partner: String,
}

pub(super) struct Place {
    pub(super) thread: Option<String>,
    pub(super) lead: Option<String>,
    pub(super) create_lead: bool,
    pub(super) partner: Option<String>,
    pub(super) deal: Option<String>,
    pub(super) tell: bool,
    pub(super) fill_phone: bool,
    pub(super) fill_user: bool,
    pub(super) fill_name: bool,
    pub(super) fill_lead_phone: bool,
    pub(super) fill_lead_name: bool,
}

pub(super) async fn resolve(
    handle: &Handle,
    company: &str,
    user_id: &Option<String>,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> Result<Place> {
    company::write_company(handle, Some(company))?;
    if let Some(user) = user_id
        && let Some(thread) = thread_by(handle, company, "user_id", user).await?
    {
        return place_on_thread(handle, company, thread, user_id, phone, profile_name).await;
    }
    if let Some(number) = phone
        && let Some(thread) = thread_by(handle, company, "phone", number).await?
    {
        return place_on_thread(handle, company, thread, user_id, phone, profile_name).await;
    }
    if let Some(number) = phone {
        let leads = leads_with_phone(handle, company, number).await?;
        if leads.len() == 1 {
            let lead = leads.into_iter().next().expect("one lead");
            return new_thread_on(handle, company, lead, phone, profile_name).await;
        }
        // Several leads share these digits: do not guess which one.
        if !leads.is_empty() {
            return Ok(stranger());
        }
        let deals = deals_with_phone(handle, company, number).await?;
        if deals.len() == 1 {
            let deal = deals.into_iter().next().expect("one deal");
            if let Some(lead) = deal.lead {
                return new_thread_on(handle, company, lead, phone, profile_name).await;
            }
            return Ok(Place {
                thread: None,
                lead: None,
                create_lead: true,
                partner: Some(deal.partner),
                deal: Some(deal.id),
                tell: false,
                fill_phone: false,
                fill_user: false,
                fill_name: false,
                fill_lead_phone: false,
                fill_lead_name: false,
            });
        }
        // Several partners with the same digits: do not guess which customer.
        if deals.is_empty()
            && let Some(partner) =
                xlarge_module_partners::published::customer_by_digits(handle, number).await?
        {
            if let Some(lead) = newest_open_lead(handle, company, &partner).await? {
                return new_thread_on(handle, company, lead, phone, profile_name).await;
            }
            return Ok(Place {
                thread: None,
                lead: None,
                create_lead: true,
                partner: Some(partner),
                deal: None,
                tell: false,
                fill_phone: false,
                fill_user: false,
                fill_name: false,
                fill_lead_phone: false,
                fill_lead_name: false,
            });
        }
    }
    Ok(stranger())
}

fn stranger() -> Place {
    Place {
        thread: None,
        lead: None,
        create_lead: true,
        partner: None,
        deal: None,
        tell: true,
        fill_phone: false,
        fill_user: false,
        fill_name: false,
        fill_lead_phone: false,
        fill_lead_name: false,
    }
}

async fn place_on_thread(
    handle: &Handle,
    company: &str,
    thread: ThreadRow,
    user_id: &Option<String>,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> Result<Place> {
    company::write_company(handle, Some(company))?;
    let lead_bits = lead_bits(handle, company, &thread.lead).await?;
    let fill_phone = match phone {
        Some(number) if thread.phone.is_none() => {
            owner_of(handle, company, "phone", number).await?.is_none()
        }
        _ => false,
    };
    let fill_user = match user_id {
        Some(user) if thread.user_id.is_none() => {
            owner_of(handle, company, "user_id", user).await?.is_none()
        }
        _ => false,
    };
    let fill_name = profile_name.is_some() && thread.profile_name.is_none();
    let (fill_lead_phone, fill_lead_name) = lead_fills(&lead_bits, phone, profile_name);
    Ok(Place {
        thread: Some(thread.id),
        lead: Some(thread.lead),
        create_lead: false,
        partner: None,
        deal: None,
        tell: false,
        fill_phone,
        fill_user,
        fill_name,
        fill_lead_phone,
        fill_lead_name,
    })
}

async fn new_thread_on(
    handle: &Handle,
    company: &str,
    lead: String,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> Result<Place> {
    company::write_company(handle, Some(company))?;
    let lead_bits = lead_bits(handle, company, &lead).await?;
    let (fill_lead_phone, fill_lead_name) = lead_fills(&lead_bits, phone, profile_name);
    Ok(Place {
        thread: None,
        lead: Some(lead),
        create_lead: false,
        partner: None,
        deal: None,
        tell: false,
        fill_phone: false,
        fill_user: false,
        fill_name: false,
        fill_lead_phone,
        fill_lead_name,
    })
}

fn lead_fills(
    lead: &LeadBits,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> (bool, bool) {
    let phone_blank = lead
        .phone
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty);
    let name_blank = lead
        .contact
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty);
    (
        phone.is_some() && phone_blank,
        profile_name.is_some() && name_blank,
    )
}
pub(super) async fn lead_of_message(
    handle: &Handle,
    company: &str,
    meta_id: &str,
) -> Result<Option<String>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(lead) FROM crm_whatsapp_message
             WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("meta_id", meta_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn thread_by(
    handle: &Handle,
    company: &str,
    field: &str,
    value: &str,
) -> Result<Option<ThreadRow>> {
    company::write_company(handle, Some(company))?;
    // Two whole literals. A name chosen in a variable is a query body the
    // boundary scan will not accept, even when both choices are this code's.
    if field == "user_id" {
        let mut response = handle
            .company_read()
            .conn()
            .query(
                "SELECT record::id(id) AS id, user_id, phone, profile_name, record::id(lead) AS lead
                 FROM crm_whatsapp_thread
                 WHERE user_id = $value AND company_ref = type::record('company', $company) LIMIT 1",
            )
            .bind(("company", company.to_string()))
            .bind(("value", value.to_string()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<ThreadRow> = response.take(0).map_err(AppError::from)?;
        return Ok(found.into_iter().next());
    }
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT record::id(id) AS id, user_id, phone, profile_name, record::id(lead) AS lead
             FROM crm_whatsapp_thread
             WHERE phone = $value AND company_ref = type::record('company', $company) LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("value", value.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<ThreadRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn owner_of(
    handle: &Handle,
    company: &str,
    field: &str,
    value: &str,
) -> Result<Option<String>> {
    company::write_company(handle, Some(company))?;
    if field == "user_id" {
        let mut response = handle
            .company_read()
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM crm_whatsapp_thread
                 WHERE user_id = $value AND company_ref = type::record('company', $company) LIMIT 1",
            )
            .bind(("company", company.to_string()))
            .bind(("value", value.to_string()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = response.take(0).map_err(AppError::from)?;
        return Ok(found.into_iter().next());
    }
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM crm_whatsapp_thread
             WHERE phone = $value AND company_ref = type::record('company', $company) LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("value", value.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn lead_bits(handle: &Handle, company: &str, id: &str) -> Result<LeadBits> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT phone, contact FROM ONLY type::record('crm_lead', $id)
             WHERE company_ref = type::record('company', $company)",
        )
        .bind(("company", company.to_string()))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LeadBits> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::new("crm.no_such_lead").on_field("lead"))
}

async fn leads_with_phone(handle: &Handle, company: &str, digits: &str) -> Result<Vec<String>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT record::id(id) AS id, phone FROM crm_lead
             WHERE phone != NONE AND merged_into = NONE
               AND company_ref = type::record('company', $company)",
        )
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<IdPhone> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter(|row| {
            row.phone
                .as_deref()
                .and_then(xlarge_module_partners::published::digits)
                .as_deref()
                == Some(digits)
        })
        .map(|row| row.id)
        .collect())
}

async fn deals_with_phone(handle: &Handle, company: &str, digits: &str) -> Result<Vec<DealHit>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT record::id(id) AS id, phone,
                    IF lead = NONE THEN NONE ELSE record::id(lead) END AS lead,
                    record::id(partner) AS partner
             FROM crm_deal WHERE state = 'active' AND phone != NONE
               AND company_ref = type::record('company', $company)",
        )
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<DealHit> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter(|row| {
            row.phone
                .as_deref()
                .and_then(xlarge_module_partners::published::digits)
                .as_deref()
                == Some(digits)
        })
        .collect())
}

async fn newest_open_lead(handle: &Handle, company: &str, partner: &str) -> Result<Option<String>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM crm_lead
             WHERE state = 'active' AND merged_into = NONE
                 AND partner = type::record('partner', $partner)
                 AND company_ref = type::record('company', $company)
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("partner", partner.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}
