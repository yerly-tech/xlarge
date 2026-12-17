use serde::Serialize;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::place::{lead_of_message, resolve};
use super::wire::{Asked, Incoming, IncomingStatus, acceptable, acceptable_status};
use super::write::write_message;

/// What one kept call did. `lead` is the first lead this call touched, so
/// the chain can point at it. The words are not in here.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub kept: i64,
    pub already: i64,
    pub lead: Option<String>,
}

/// The registry write. Only the machine's own door may call it: a person
/// holding `crm.write` must not forge an inbound message.
pub async fn keep(ctx: &Ctx, input: serde_json::Value) -> Result<Kept> {
    if !ctx.principal().is_system() {
        return Err(AppError::forbidden("action.not_allowed"));
    }
    let asked: Asked =
        serde_json::from_value(input).map_err(|_| AppError::new("action.bad_input"))?;
    let company = asked.company.clone().unwrap_or_else(|| {
        ctx.handle()
            .company_scope()
            .current
            .unwrap_or_else(|| "the".to_string())
    });
    company::write_company(ctx.handle(), Some(&company))?;
    let mut kept = 0i64;
    let mut already = 0i64;
    let mut lead = None;
    for mut message in asked.messages {
        if message.kind == "other" {
            message.body = None;
        }
        if !acceptable(&message) {
            continue;
        }
        match keep_message(ctx.handle(), &company, &message).await? {
            Outcome::Kept { lead: id } => {
                kept += 1;
                if lead.is_none() {
                    lead = Some(id);
                }
            }
            Outcome::Already { lead: id } => {
                already += 1;
                if lead.is_none() {
                    lead = id;
                }
            }
        }
    }
    for status in asked.statuses {
        if keep_status(ctx.handle(), &company, &status).await? {
            kept += 1;
        }
    }
    Ok(Kept {
        kept,
        already,
        lead,
    })
}

enum Outcome {
    Kept { lead: String },
    Already { lead: Option<String> },
}

async fn keep_message(handle: &Handle, company: &str, message: &Incoming) -> Result<Outcome> {
    company::write_company(handle, Some(company))?;
    if let Some(lead) = lead_of_message(handle, company, &message.meta_id).await? {
        return Ok(Outcome::Already { lead: Some(lead) });
    }
    let place = resolve(
        handle,
        company,
        &message.user_id,
        &message.phone,
        &message.profile_name,
    )
    .await?;
    let written = write_message(handle, company, message, &place).await;
    match written {
        Ok(lead) => Ok(Outcome::Kept { lead }),
        Err(err) if err.code == "crm.whatsapp_kept" => Ok(Outcome::Already {
            lead: lead_of_message(handle, company, &message.meta_id).await?,
        }),
        Err(err) if err.code == "db.duplicate" => {
            if let Some(lead) = lead_of_message(handle, company, &message.meta_id).await? {
                return Ok(Outcome::Already { lead: Some(lead) });
            }
            // The thread lost a race. Attach to the one that won, once.
            let again = resolve(
                handle,
                company,
                &message.user_id,
                &message.phone,
                &message.profile_name,
            )
            .await?;
            if again.thread.is_none() && again.create_lead {
                return Err(err);
            }
            let lead = write_message(handle, company, message, &again).await?;
            Ok(Outcome::Kept { lead })
        }
        Err(err) => Err(err),
    }
}

fn state_rank(state: &str) -> i64 {
    match state {
        "sent" => 1,
        "failed" => 2,
        "delivered" => 3,
        "read" => 4,
        _ => 0,
    }
}

async fn keep_status(handle: &Handle, company: &str, status: &IncomingStatus) -> Result<bool> {
    company::write_company(handle, Some(company))?;
    if !acceptable_status(status) {
        return Ok(false);
    }
    let rank = state_rank(&status.state);
    let mut committed = handle
        .guarded(
            "LET $was = (SELECT state, at FROM crm_whatsapp_receipt
                 WHERE reply = $reply AND company_ref = type::record('company', $company) LIMIT 1)[0];
             LET $at_dt = type::datetime($at);
             LET $was_rank = IF $was = NONE THEN 0
                 ELSE IF $was.state = 'read' THEN 4
                 ELSE IF $was.state = 'delivered' THEN 3
                 ELSE IF $was.state = 'failed' THEN 2
                 ELSE 1 END;
             LET $advance = IF $was = NONE {
                 true
             } ELSE {
                 ($rank > $was_rank AND $at_dt >= $was.at)
                     OR ($rank = $was_rank AND $at_dt > $was.at)
             };
             IF $was = NONE {
                 CREATE crm_whatsapp_receipt SET
                     company_ref = type::record('company', $company),
                     reply = $reply,
                     state = $state,
                     at = $at_dt;
             } ELSE IF $advance {
                 UPDATE crm_whatsapp_receipt SET state = $state, at = $at_dt
                     WHERE reply = $reply AND company_ref = type::record('company', $company);
             };
             IF $advance {
                 LET $thread = (SELECT VALUE record::id(thread) FROM crm_whatsapp_reply
                     WHERE meta_id = $reply AND company_ref = type::record('company', $company) LIMIT 1)[0];
                 IF $thread != NONE {
                     UPDATE type::record('crm_whatsapp_thread', $thread) SET version = version + 1
                     WHERE company_ref = type::record('company', $company);
                 };
             };
             RETURN $advance;",
        )
        .bind("company", company)
        .bind("reply", &status.reply)
        .bind("state", &status.state)
        .bind("rank", rank)
        .bind("at", &status.at)
        .run()
        .await?;
    Ok(committed.answer::<Option<bool>>()?.unwrap_or(false))
}
