//! Scheduled campaign dispatch: starting due campaigns, queuing waiting
//! recipients within daily limits, and finishing campaigns once nobody waits.

use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::outgoing::{self, Limits, Outgoing};

use crate::mailing;
use crate::model::{CampaignRow, Sent};
use crate::trial;

use super::consent::consent_on;
use super::tracking::tracked_body;
use super::{FIELDS, row, settings_in, step, today};

const SENDING_RECIPIENT_FIELDS: &str = "record::id(id) AS id, address, IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, name, state, reason, \
     queued_on, opened_at, clicked_at, bounced_on, bounce_kind";

/// The share of the server's daily mail a campaign may take, in per cent,
/// unless the operator says otherwise (`XLARGE_CAMPAIGN_SHARE`): a quarter, so
/// one campaign cannot use up what a whole company sends.
pub const SHARE: &str = "XLARGE_CAMPAIGN_SHARE";
pub const DEFAULT_SHARE: i64 = 25;

pub fn share_from_environment() -> i64 {
    std::env::var(SHARE)
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|share| (1..=100).contains(share))
        .unwrap_or(DEFAULT_SHARE)
}

fn day_id(company_id: &str, day: &str) -> String {
    if company_id == "the" {
        day.to_string()
    } else {
        format!("{company_id}:{day}")
    }
}

#[derive(serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct SendingRecipient {
    id: String,
    address: Option<String>,
    partner: Option<String>,
    state: String,
    reason: Option<String>,
}

/// The withdrawal line every mail ends with, in Turkish and in English.
fn ending(link: &str) -> String {
    // turkish-on-purpose: the line is read by Turkish recipients as written.
    format!("\n\n--\nBu e-postaları almak istemiyorsanız: {link}\nTo stop these mails: {link}\n")
}

/// One pass of the sending, run by the job: campaigns whose time has come
/// start, once (their row moved to sending at the version read); each sending
/// one queues its waiting recipients whose consent stands today, no more than
/// each company's share of the day's limit left, the rest waiting for the
/// next pass or the next day; one with nobody left waiting is sent. Nothing
/// at all while the owner has not turned sending on.
pub async fn send_due(ctx: &Ctx, limits: Limits, share: i64) -> Result<Sent> {
    let handle = ctx.handle();
    let mut done = Sent::default();
    let day = today(ctx);
    // What the outbox already learned about these mails: a held address is a
    // hard bounce, a given-up one soft (gap B43).
    let _ = mailing::sweep_bounces(handle, &day).await?;
    let now = ctx.now();
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, version,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM campaign
             WHERE state = 'scheduled' AND send_at <= <datetime> $now
               AND retention_until > <datetime> $now {READ_AND}"
        ))
        .bind(("now", now.to_rfc3339()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let due: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    for one in due {
        let (Some(id), Some(version), Some(company_id)) = (
            one["id"].as_str(),
            one["version"].as_i64(),
            one["company"].as_str(),
        ) else {
            continue;
        };
        if !settings_in(handle, company_id).await?.sending_on {
            continue;
        }
        if step(ctx, id, version, "sending", None).await.is_ok() {
            done.started += 1;
        }
    }
    // The campaigns' share of the server's day, kept by the day's counter in
    // the statement that claims each recipient; none where the server sets no
    // daily limit.
    let cap: Option<i64> = limits.per_day.map(|per_day| (per_day * share / 100).max(1));
    let mut full = std::collections::HashSet::new();
    let base = xlarge_platform::mail::address_of(ctx.tenant()).unwrap_or_default();
    let mut sending = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM campaign WHERE state = 'sending'
               AND retention_until > type::datetime($now) {READ_AND}
             ORDER BY send_at, id"
        ))
        .bind(("now", now.to_rfc3339()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let sending: Vec<CampaignRow> = sending.take(0).map_err(AppError::from)?;
    for campaign in sending {
        if full.contains(&campaign.company)
            || !settings_in(handle, &campaign.company).await?.sending_on
        {
            continue;
        }
        company::write_company(handle, Some(&campaign.company))?;
        // No trial: the loop below sends `campaign.subject`, as it always did.
        let trying = trial::on(handle, &campaign.id).await?;
        let (open, companies) = company::bound(handle);
        let mut found = handle
            .conn()
            .query(format!(
                "SELECT {SENDING_RECIPIENT_FIELDS} FROM campaign_recipient
                     WHERE campaign = type::record('campaign', $id) AND state = 'waiting'
                       AND company = type::record('company', $company) {READ_AND}
                     ORDER BY address LIMIT 500"
            ))
            .bind(("id", campaign.id.clone()))
            .bind(("company", campaign.company.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?;
        let waiting: Vec<SendingRecipient> = found.take(0).map_err(AppError::from)?;
        let mut left_waiting = waiting.len();
        for recipient in waiting {
            // An erased recipient has no address, and is written to by nobody.
            // A hard bounce stops every later mail to that address.
            let standing = match &recipient.address {
                Some(address) => {
                    match consent_on(handle, &campaign.company, address, &day).await? {
                        Some(reason) => Some(reason),
                        None if mailing::hard_bounced_in(handle, &campaign.company, address)
                            .await? =>
                        {
                            Some("bounced")
                        }
                        None => None,
                    }
                }
                None => Some("withdrawn"),
            };
            if let Some(reason) = standing {
                handle
                    .guarded(
                        "UPDATE type::record('campaign_recipient', $id)
                             SET state = 'skipped', reason = $reason
                             WHERE state = 'waiting' AND company = type::record('company', $company);",
                    )
                    .bind("id", &recipient.id)
                    .bind("company", &campaign.company)
                    .bind("reason", reason)
                    .run()
                    .await?;
                done.skipped += 1;
                left_waiting -= 1;
                continue;
            }
            let slot = if trying {
                let Some(slot) = trial::choose(ctx, &campaign).await? else {
                    // The sample has gone and the wait has not. This recipient
                    // stays waiting, and the campaign stays sending.
                    continue;
                };
                slot
            } else {
                trial::Slot::plain(campaign.subject.clone())
            };
            // Claimed before its mail is queued: one pass takes a recipient,
            // at its state, and counts it on the day, or none does.
            let (secret, kept) = xlarge_platform::identity::new_link_secret();
            let counter = day_id(&campaign.company, &day);
            let claimed = handle
                .guarded(
                    "LET $counted = (UPSERT type::record('campaign_day', $counter)
                         SET company = type::record('company', $company), queued += 1
                         RETURN VALUE queued);
                     IF ($cap ?? NONE) != NONE AND $counted[0] > $cap { THROW '{\"code\":\"campaigns.day_full\"}' };
                     LET $taken = (UPDATE type::record('campaign_recipient', $id)
                         SET state = 'queued', queued_on = $day, token_hash = $kept
                         WHERE state = 'waiting' AND company = type::record('company', $company) RETURN VALUE id);
                     IF array::len($taken) = 0 { THROW '{\"code\":\"campaigns.taken\"}' };",
                )
                .bind("id", &recipient.id)
                .bind("counter", &counter)
                .bind("company", &campaign.company)
                .bind("day", &day)
                .bind("cap", cap)
                .bind("kept", kept)
                .run()
                .await;
            match claimed {
                Ok(_) => {}
                Err(err) if err.code == "campaigns.day_full" => {
                    trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                        .await?;
                    full.insert(campaign.company.clone());
                    break;
                }
                Err(err) if err.code == "campaigns.taken" => {
                    trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                        .await?;
                    left_waiting -= 1;
                    continue;
                }
                Err(err) => {
                    trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                        .await?;
                    return Err(err);
                }
            }
            if let Err(err) = trial::keep(ctx, &recipient.id, &campaign.company, &slot).await {
                trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                    .await?;
                handle
                    .guarded(
                        "UPDATE type::record('campaign_recipient', $id)
                             SET state = 'waiting', queued_on = NONE, token_hash = NONE
                             WHERE state = 'queued' AND company = type::record('company', $company);
                         UPDATE type::record('campaign_day', $counter) SET queued -= 1
                             WHERE company = type::record('company', $company) AND queued > 0;",
                    )
                    .bind("id", &recipient.id)
                    .bind("counter", &counter)
                    .bind("company", &campaign.company)
                    .bind("day", &day)
                    .run()
                    .await?;
                return Err(err);
            }
            let link = format!("{base}/mail/unsubscribe?t={secret}");
            let body = tracked_body(handle, &campaign.id, &campaign.body, &base, &secret).await?;
            let queued = outgoing::queue(
                ctx,
                Outgoing {
                    kind: "campaign".into(),
                    about: format!("campaign:{}:{}", campaign.company, campaign.id),
                    address: recipient.address.clone().unwrap_or_default(),
                    subject: slot.subject.clone(),
                    body: format!("{}{}", body, ending(&link)),
                    files: Vec::new(),
                    draft: false,
                    for_whom: recipient
                        .partner
                        .as_ref()
                        .map(|partner| format!("partner:{partner}")),
                },
            )
            .await;
            if let Err(err) = queued {
                // Not queued: the recipient waits again and the day gives its
                // place back. A sample place comes back with it.
                trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                    .await?;
                handle
                    .guarded(
                        "UPDATE type::record('campaign_recipient', $id)
                             SET state = 'waiting', queued_on = NONE, token_hash = NONE
                             WHERE state = 'queued' AND company = type::record('company', $company);
                         UPDATE type::record('campaign_day', $counter) SET queued -= 1
                             WHERE company = type::record('company', $company) AND queued > 0;",
                    )
                    .bind("id", &recipient.id)
                    .bind("counter", &counter)
                    .bind("company", &campaign.company)
                    .bind("day", &day)
                    .run()
                    .await?;
                return Err(err);
            }
            done.queued += 1;
            left_waiting -= 1;
        }
        // The 500 above are one pass, not the list. A page that finished can
        // still leave people waiting, and `sent` does not come back to
        // `sending`, so the rest would never be mailed.
        if left_waiting == 0 && !still_waiting(handle, &campaign.id, &campaign.company).await? {
            let fresh = row(handle, &campaign.id).await?;
            if step(ctx, &fresh.id, fresh.version, "sent", None)
                .await
                .is_ok()
            {
                done.finished += 1;
            }
        }
    }
    Ok(done)
}

/// Whether a recipient of this campaign is still `waiting`. The pass reads
/// 500, so finishing that page is not the same as finishing the campaign.
async fn still_waiting(handle: &Handle, campaign: &str, company_id: &str) -> Result<bool> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT count() AS n FROM campaign_recipient
                 WHERE campaign = type::record('campaign', $id) AND state = 'waiting'
                   AND company = type::record('company', $company) {READ_AND}
                 GROUP ALL"
        ))
        .bind(("id", campaign.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row.get("n"))
        .and_then(|value| value.as_i64())
        .unwrap_or(0)
        > 0)
}
