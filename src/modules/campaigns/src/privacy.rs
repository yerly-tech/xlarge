//! Purpose, readers and finite retention for campaigns (spec 201).

use chrono::{DateTime, Utc};
use serde::Serialize;
use xlarge_platform::company::READ_AND;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

pub const READERS: &str = "campaigns.read";
const EVIDENCE_MONTHS: u32 = 36;

#[derive(Debug, Clone)]
pub struct Policy {
    pub purpose: String,
    pub retention_until: DateTime<Utc>,
}

impl Policy {
    pub fn choose(ctx: &Ctx, purpose: &str, retention_until: &str) -> Result<Self> {
        let purpose = tidy(Some(purpose.to_string()))
            .filter(|purpose| purpose.chars().count() <= 500)
            .ok_or_else(|| AppError::new("campaigns.retention_required").on_field("purpose"))?;
        let retention_until = xlarge_platform::clock::instant(retention_until, ctx.timezone())
            .ok_or_else(|| AppError::new("campaigns.bad_retention").on_field("retentionUntil"))?;
        if retention_until <= ctx.now() {
            return Err(AppError::new("campaigns.retention_future").on_field("retentionUntil"));
        }
        Ok(Self {
            purpose,
            retention_until,
        })
    }
}

pub fn current(
    ctx: &Ctx,
    purpose: Option<&str>,
    retention_until: Option<DateTime<Utc>>,
) -> Result<()> {
    if purpose.is_none_or(|purpose| purpose.trim().is_empty()) || retention_until.is_none() {
        return Err(AppError::new("campaigns.retention_required").on_field("retentionUntil"));
    }
    if retention_until.is_some_and(|until| until <= ctx.now()) {
        return Err(AppError::new("campaigns.expired").on_field("retentionUntil"));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Swept {
    pub recipients: usize,
    pub bounces: usize,
    pub sms_recipients: usize,
    pub consent_evidence: usize,
}

/// Erase personal campaign content at its chosen expiry. Recipient and bounce
/// rows stay for aggregate counts. Withdrawn consent keeps only its digest and
/// evidence for three years, then the whole row goes.
pub async fn sweep(ctx: &Ctx) -> Result<Swept> {
    let handle = ctx.handle();
    let cutoff = ctx
        .today()
        .date
        .checked_sub_months(chrono::Months::new(EVIDENCE_MONTHS))
        .unwrap_or(ctx.today().date)
        .format("%Y-%m-%d")
        .to_string();
    let (open, companies) = xlarge_platform::company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "UPDATE campaign_recipient SET address = NONE, name = NONE, partner = NONE,
                 token_hash = NONE, variant = NONE
             WHERE campaign.retention_until != NONE
               AND campaign.retention_until <= type::datetime($now)
               AND (address != NONE OR name != NONE OR partner != NONE
                    OR token_hash != NONE OR variant != NONE) {READ_AND};
             UPDATE campaign_bounce SET address = NONE, why = NONE
             WHERE campaign.retention_until != NONE
               AND campaign.retention_until <= type::datetime($now)
               AND (address != NONE OR why != NONE) {READ_AND};
             UPDATE sms_campaign_recipient SET phone = NONE, name = NONE, iys_consent = false
             WHERE campaign.retention_until != NONE
               AND campaign.retention_until <= type::datetime($now)
               AND (phone != NONE OR name != NONE OR iys_consent = true) {READ_AND};
             SELECT VALUE record::id(id) FROM contact_consent
             WHERE address = NONE AND address_hash != NONE AND withdrawn_on != NONE
               AND withdrawn_on < $cutoff {READ_AND} ORDER BY id LIMIT 500;
             SELECT VALUE record::id(id) FROM iys_evidence
             WHERE phone = NONE AND status = 'withdrawn' AND withdrawn_at != NONE
               AND withdrawn_at < type::datetime($cutoff_instant) {READ_AND} ORDER BY id LIMIT 500;"
        ))
        .bind(("now", ctx.now().to_rfc3339()))
        .bind(("cutoff", cutoff))
        .bind((
            "cutoff_instant",
            ctx.now()
                .checked_sub_months(chrono::Months::new(EVIDENCE_MONTHS))
                .unwrap_or(ctx.now())
                .to_rfc3339(),
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let recipients: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let bounces: Vec<serde_json::Value> = found.take(1).map_err(AppError::from)?;
    let sms_recipients: Vec<serde_json::Value> = found.take(2).map_err(AppError::from)?;
    let evidence: Vec<String> = found.take(3).map_err(AppError::from)?;
    let registry_evidence: Vec<String> = found.take(4).map_err(AppError::from)?;
    for id in &evidence {
        let (open, companies) = xlarge_platform::company::bound(handle);
        handle
            .conn()
            .query(format!(
                "DELETE type::record('contact_consent', $id)
                 WHERE address = NONE AND address_hash != NONE {READ_AND}"
            ))
            .bind(("id", id.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .and_then(|answer| answer.check())
            .map_err(AppError::from)?;
    }
    for id in &registry_evidence {
        let (open, companies) = xlarge_platform::company::bound(handle);
        handle
            .conn()
            .query(format!(
                "DELETE type::record('iys_evidence', $id)
                 WHERE phone = NONE AND status = 'withdrawn' {READ_AND}"
            ))
            .bind(("id", id.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .and_then(|answer| answer.check())
            .map_err(AppError::from)?;
    }
    Ok(Swept {
        recipients: recipients.len(),
        bounces: bounces.len(),
        sms_recipients: sms_recipients.len(),
        consent_evidence: evidence.len() + registry_evidence.len(),
    })
}
