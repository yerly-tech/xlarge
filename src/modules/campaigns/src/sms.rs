//! SMS campaigns (spec 192, spec 201): a short text to the numbers with current
//! IYS evidence, none of them on the communication module's opt-out list.
//! Money is spent per message, so each recipient is marked once and a missing
//! provider stops the run instead of pretending it went.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

const FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, title, body, state, sent_at, created_at, version, readers, purpose, retention_until";
const RECIPIENT_FIELDS: &str = "phone, name, state, reason";
const STALE: &str = "{\"code\":\"campaigns.stale\",\"field\":\"version\"}";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SmsCampaignRow {
    pub id: String,
    pub company: String,
    pub title: String,
    pub body: String,
    pub state: String,
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
    pub readers: String,
    pub purpose: Option<String>,
    pub retention_until: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SmsRecipient {
    pub phone: Option<String>,
    pub name: Option<String>,
    pub state: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmsCampaign {
    #[serde(flatten)]
    pub row: SmsCampaignRow,
    #[serde(rename = "items")]
    pub recipients: Vec<SmsRecipient>,
    pub sent: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSmsCampaign {
    pub title: String,
    pub body: String,
    pub purpose: String,
    pub retention_until: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SmsNumbers {
    pub id: String,
    pub version: i64,
    pub phones: Vec<String>,
    /// A legacy cache only; registry evidence is recorded through `iys`.
    #[serde(default)]
    pub iys_consent: bool,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SmsAt {
    pub id: String,
    pub version: i64,
}

async fn row(handle: &Handle, id: &str) -> Result<SmsCampaignRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('sms_campaign', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<SmsCampaignRow> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("campaigns.no_such_campaign").with("id", id))
}

pub async fn campaigns(handle: &Handle) -> Result<Vec<SmsCampaignRow>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM sms_campaign WHERE {READ_IN} ORDER BY created_at DESC LIMIT 200"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn campaign(handle: &Handle, id: &str) -> Result<SmsCampaign> {
    let row = row(handle, id).await?;
    company::write_company(handle, Some(&row.company))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RECIPIENT_FIELDS} FROM sms_campaign_recipient
             WHERE campaign = type::record('sms_campaign', $id)
               AND company = type::record('company', $company) {READ_AND}
             ORDER BY phone LIMIT 2000"
        ))
        .bind(("id", row.id.clone()))
        .bind(("company", row.company.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let recipients: Vec<SmsRecipient> = found.take(0).map_err(AppError::from)?;
    let sent = recipients.iter().filter(|one| one.state == "sent").count();
    let skipped = recipients
        .iter()
        .filter(|one| one.state == "skipped")
        .count();
    Ok(SmsCampaign {
        row,
        recipients,
        sent,
        skipped,
    })
}

pub async fn create(ctx: &Ctx, asked: NewSmsCampaign) -> Result<SmsCampaign> {
    let title = asked.title.trim().to_string();
    let body = asked.body.trim().to_string();
    if title.is_empty() || title.len() > 200 {
        return Err(AppError::new("campaigns.sms_bad_title").on_field("title"));
    }
    if body.is_empty() || body.len() > 1000 {
        return Err(AppError::new("campaigns.sms_bad_body").on_field("body"));
    }
    let policy = crate::privacy::Policy::choose(ctx, &asked.purpose, &asked.retention_until)?;
    let id = xlarge_platform::ids::new_id();
    let company_id = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('sms_campaign', $id) SET
                 company = type::record('company', $company),
                 title = $title, body = $body, state = 'draft', version = 1,
                 readers = 'campaigns.read', purpose = $purpose,
                 retention_until = type::datetime($retention_until);",
        )
        .bind(("company", company_id))
        .bind(("id", id.clone()))
        .bind(("title", title))
        .bind(("body", body))
        .bind(("purpose", policy.purpose))
        .bind(("retention_until", policy.retention_until.to_rfc3339()))
        .await
        .and_then(|answer| answer.check())
        .map_err(AppError::from)?;
    campaign(ctx.handle(), &id).await
}

pub async fn add_recipients(ctx: &Ctx, asked: SmsNumbers) -> Result<SmsCampaign> {
    let was = row(ctx.handle(), &asked.id).await?;
    company::write_company(ctx.handle(), Some(&was.company))?;
    if was.state != "draft" {
        return Err(AppError::new("campaigns.sms_already_sent").on_field("id"));
    }
    if asked.phones.is_empty() {
        return Err(AppError::new("campaigns.sms_needs_numbers").on_field("phones"));
    }
    for raw in &asked.phones {
        let phone = xlarge_platform::phone::kept(Some(raw.clone()))?
            .ok_or_else(|| AppError::new("communication.sms_not_a_number").on_field("phones"))?;
        ctx.handle()
            .conn()
            .query(
                "IF array::len(SELECT VALUE id FROM sms_campaign_recipient
                        WHERE campaign = type::record('sms_campaign', $id)
                          AND company = type::record('company', $company)
                          AND phone = $phone) = 0 {
                     CREATE sms_campaign_recipient SET
                         company = type::record('company', $company),
                         campaign = type::record('sms_campaign', $id),
                         phone = $phone, name = $name, iys_consent = $consent;
                 };",
            )
            .bind(("company", was.company.clone()))
            .bind(("id", asked.id.clone()))
            .bind(("phone", phone))
            .bind(("name", asked.name.clone()))
            .bind(("consent", asked.iys_consent))
            .await
            .and_then(|answer| answer.check())
            .map_err(AppError::from)?;
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('sms_campaign', $id)
                 SET version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("company", &was.company)
        .bind("id", asked.id.clone())
        .bind("version", asked.version)
        .run()
        .await?;
    campaign(ctx.handle(), &asked.id).await
}

/// Send one draft once. A recipient without current registry evidence, or one
/// on the communication module's opt-out list, is skipped and the reason kept.
pub async fn send(ctx: &Ctx, asked: SmsAt) -> Result<SmsCampaign> {
    send_using(ctx, asked, crate::iys::wired()).await
}

pub async fn send_using(
    ctx: &Ctx,
    asked: SmsAt,
    registry: Option<&dyn crate::iys::Registry>,
) -> Result<SmsCampaign> {
    if !ctx.workspace_has("communication") {
        return Err(AppError::new("campaigns.sms_not_configured"));
    }
    let was = row(ctx.handle(), &asked.id).await?;
    company::write_company(ctx.handle(), Some(&was.company))?;
    if was.state != "draft" {
        return Err(AppError::new("campaigns.sms_already_sent").on_field("id"));
    }
    crate::privacy::current(ctx, was.purpose.as_deref(), was.retention_until)?;
    if registry.is_none() {
        return Err(AppError::new("campaigns.iys_not_configured"));
    }
    // A number is claimed before it is handed to communication, which charges
    // the partners' wallet: both are asked before the first claim.
    for module in ["communication", "partners"] {
        ctx.refuse_read_only(module, "campaigns.send_sms_campaign")?;
    }
    let (open, companies) = company::bound(ctx.handle());
    const EVIDENCE_FIELDS: &str = crate::iys::FIELDS;
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, phone, iys_consent,
                 {{ LET $number = phone; (
                     SELECT {EVIDENCE_FIELDS} FROM iys_evidence
                     WHERE phone_hash = crypto::sha256(string::lowercase(string::trim($number)))
                       AND company = type::record('company', $company) LIMIT 1
                 )[0] }} AS evidence
             FROM sms_campaign_recipient
             WHERE campaign = type::record('sms_campaign', $id) AND state = 'waiting'
               AND company = type::record('company', $company) {READ_AND};"
        ))
        .bind(("id", was.id.clone()))
        .bind(("company", was.company.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Waiting {
        id: String,
        phone: Option<String>,
        // Kept in the query for old-row compatibility; never read as proof.
        #[allow(dead_code)]
        iys_consent: bool,
        evidence: Option<crate::iys::Evidence>,
    }
    let waiting: Vec<Waiting> = found.take(0).map_err(AppError::from)?;
    for one in waiting {
        let Some(phone) = one.phone else {
            continue;
        };
        let evidence_refusal = one
            .evidence
            .as_ref()
            .map(|proof| proof.refusal(ctx.now()))
            .unwrap_or(Some("no_evidence"));
        let skip = if evidence_refusal.is_some() {
            evidence_refusal
        } else if xlarge_module_communication::published::opted_out(ctx.handle(), &phone).await? {
            Some("opted_out")
        } else {
            None
        };
        if let Some(reason) = skip {
            mark(ctx, &one.id, &was.company, "skipped", Some(reason)).await?;
            continue;
        }
        // Claimed before the provider is called. Two sends that both read
        // `waiting` meet here, and only one of them delivers the number.
        if !claim(ctx, &one.id, &was.company).await? {
            continue;
        }
        if let Err(err) =
            xlarge_module_communication::published::send(ctx, &phone, &was.body, "marketing").await
        {
            // The message may have gone, and only the note of it was lost:
            // the number is not written to a second time.
            if !err.outcome_is_unknown() {
                finish_claim(ctx, &one.id, &was.company, false).await?;
            }
            return Err(err);
        }
        finish_claim(ctx, &one.id, &was.company, true).await?;
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('sms_campaign', $id) SET
                 state = 'sent', sent_at = time::now(), version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("company", &was.company)
        .bind("id", was.id.clone())
        .bind("version", asked.version)
        .run()
        .await?;
    campaign(ctx.handle(), &was.id).await
}

/// Take a waiting number. Nothing when another send already took it.
async fn claim(ctx: &Ctx, id: &str, company_id: &str) -> Result<bool> {
    company::write_company(ctx.handle(), Some(company_id))?;
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "UPDATE type::record('sms_campaign_recipient', $id) SET
                 state = 'unconfirmed', iys_consent = true
             WHERE state = 'waiting' AND company = type::record('company', $company)
             RETURN VALUE record::id(id)",
        )
        .bind(("company", company_id.to_string()))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let taken: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(!taken.is_empty())
}

/// Only a confirmed send has a time. A definite refusal allows another try.
async fn finish_claim(ctx: &Ctx, id: &str, company_id: &str, sent: bool) -> Result<()> {
    company::write_company(ctx.handle(), Some(company_id))?;
    ctx.handle()
        .conn()
        .query(
            "UPDATE type::record('sms_campaign_recipient', $id) SET
                 state = IF $sent THEN 'sent' ELSE 'waiting' END,
                 sent_at = IF $sent THEN time::now() ELSE NONE END
             WHERE state = 'unconfirmed' AND company = type::record('company', $company)",
        )
        .bind(("sent", sent))
        .bind(("company", company_id.to_string()))
        .bind(("id", id.to_string()))
        .await
        .and_then(|answer| answer.check())
        .map_err(AppError::from)?;
    Ok(())
}

async fn mark(
    ctx: &Ctx,
    id: &str,
    company_id: &str,
    state: &str,
    reason: Option<&str>,
) -> Result<()> {
    company::write_company(ctx.handle(), Some(company_id))?;
    ctx.handle()
        .conn()
        .query(
            "UPDATE type::record('sms_campaign_recipient', $id) SET
                 state = $state, reason = $reason, iys_consent = false
             WHERE state = 'waiting' AND company = type::record('company', $company);",
        )
        .bind(("company", company_id.to_string()))
        .bind(("id", id.to_string()))
        .bind(("state", state.to_string()))
        .bind(("reason", reason.map(str::to_string)))
        .await
        .and_then(|answer| answer.check())
        .map_err(AppError::from)?;
    Ok(())
}
