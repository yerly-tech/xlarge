use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::notify::{self, Message, To};

use crate::model::{DealRef, DealRow};
use crate::pipeline;

use super::opening::{draft_stay, point_quote};
use super::pipelines::today;
use super::reading::{deal_company, deal_row, salesperson_id};

/// The robot's own name in the chain: `script:crm-stage-robot`.
pub const ROBOT_NAME: &str = "crm-stage-robot";

/// What the robot runs. No clock, no files, no network: one call, named by
/// the job, of the deal the job names.
pub const ROBOT_SOURCE: &str = "call(input.action, #{ deal: input.deal });";

/// The only writes the robot is granted.
pub const ROBOT_GRANTS: [&str; 3] = ["crm.robot_remind", "crm.robot_todo", "crm.robot_quote"];

fn action_of(robot: &str) -> Option<&'static str> {
    match robot {
        "remind" => Some("crm.robot_remind"),
        "todo" => Some("crm.robot_todo"),
        "quote" => Some("crm.robot_quote"),
        _ => None,
    }
}

/// One action for each deal that has sat in its stage for the stage's whole
/// days, counted in the workspace's own day. The mark is written after the
/// script returns, so a crash before it leaves the deal for the next night.
/// Each write is still once for that stay: the to-do and the draft are named
/// by the deal and the day it entered the stage (design rule 8). Moving the
/// deal, so that day changes, is a new stay and may act again.
pub async fn stage_robot(ctx: &Ctx) -> Result<usize> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Waiting {
        id: String,
        entered_on: String,
        days: i64,
        robot: String,
    }
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, entered_on, stage.days AS days, stage.robot AS robot
             FROM crm_deal
             WHERE state = 'active' AND robot_on = NONE
                 AND stage.robot != NONE AND stage.days != NONE AND {READ_IN_REF}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    let day = today(ctx);
    let mut acted = 0usize;
    for deal in waiting {
        let Some(action) = action_of(&deal.robot) else {
            tracing::warn!(deal = %deal.id, robot = %deal.robot, "stage robot: not one of the three");
            continue;
        };
        let sat = xlarge_platform::plan::days_between(&deal.entered_on, &day).unwrap_or(0);
        if sat < deal.days {
            continue;
        }
        let outcome = xlarge_scripts::run_narrow(
            ctx,
            ROBOT_NAME,
            ROBOT_GRANTS
                .iter()
                .map(|grant| (*grant).to_string())
                .collect(),
            ROBOT_SOURCE,
            serde_json::json!({ "action": action, "deal": deal.id }),
        )
        .await;
        match outcome {
            Ok(outcome) if outcome.ended == xlarge_scripts::Ended::Ok => {
                let company = deal_company(handle, &deal.id).await?;
                company::write_company(handle, Some(&company))?;
                handle
                    .guarded(
                        "UPDATE type::record('crm_deal', $id) SET robot_on = $today,
                             version = version + 1
                         WHERE robot_on = NONE
                           AND company_ref = type::record('company', $company);",
                    )
                    .bind("company", company)
                    .bind("id", &deal.id)
                    .bind("today", &day)
                    .run()
                    .await?;
                // Asked for an approval: marked, so that tomorrow does not ask
                // again for the same stay, and not counted as acted.
                if outcome.waits == 0 {
                    acted += 1;
                }
            }
            Ok(outcome) => {
                let code = outcome
                    .answer
                    .get("code")
                    .and_then(|code| code.as_str())
                    .unwrap_or("");
                tracing::warn!(
                    deal = %deal.id,
                    action,
                    ended = ?outcome.ended,
                    code,
                    "stage robot did not act"
                );
            }
            Err(err) => {
                tracing::warn!(deal = %deal.id, action, code = %err.code, "stage robot stopped");
            }
        }
    }
    Ok(acted)
}

/// A won or lost deal is not the robot's. The night skips it, and a retry
/// of the action itself writes nothing, including when the mark was never
/// written.
fn still_open(deal: &DealRow) -> Result<()> {
    if deal.state == "active" {
        Ok(())
    } else {
        Err(AppError::new("crm.closed").on_field("state"))
    }
}

pub async fn robot_remind(ctx: &Ctx, asked: DealRef) -> Result<()> {
    let deal = deal_row(ctx.handle(), &asked.deal).await?;
    still_open(&deal)?;
    let person = salesperson_id(ctx.handle(), &deal.id)
        .await?
        .ok_or_else(|| AppError::new("crm.no_salesperson").on_field("salesperson"))?;
    let mut told = Message::to(To::Person(person), "crm.told.deal_due")
        .with(serde_json::json!({ "title": deal.title }))
        .pointing_at("screen:crm.deal");
    told.rule = Some(format!("crm.robot_remind:{}:{}", deal.id, deal.entered_on));
    told.about = Some(deal.id.clone());
    notify::raise(ctx.handle(), told).await?;
    Ok(())
}

pub async fn robot_todo(ctx: &Ctx, asked: DealRef) -> Result<()> {
    let deal = deal_row(ctx.handle(), &asked.deal).await?;
    let company = deal_company(ctx.handle(), &deal.id).await?;
    company::write_company(ctx.handle(), Some(&company))?;
    still_open(&deal)?;
    let person = salesperson_id(ctx.handle(), &deal.id)
        .await?
        .ok_or_else(|| AppError::new("crm.no_salesperson").on_field("salesperson"))?;
    // The stay's own id, not a fresh one: a second night that never saw the
    // mark finds this row and writes nothing.
    let id = stay_id(&deal.id, &deal.entered_on);
    // The job's context has no language: only the door calls with_language.
    // Store the code, and say so. A reader is shown the words in their own
    // language. A to-do a person typed, even these same letters, is not marked.
    let written = ctx
        .handle()
        .guarded(
            "IF !record::exists(type::record('crm_activity', $id)) {
                 CREATE type::record('crm_activity', $id) SET
                     company_ref = type::record('company', $company),
                     deal = type::record('crm_deal', $deal), kind = 'todo',
                     text = $text, by_robot = true, due_on = $today,
                     person = type::record('app_user', $person);
             };",
        )
        .bind("company", company)
        .bind("id", &id)
        .bind("deal", &deal.id)
        .bind("text", "crm.robot.todo_text")
        .bind("today", today(ctx))
        .bind("person", person)
        .run()
        .await;
    match written {
        Ok(_) => pipeline::mirror_saved(ctx, &id).await,
        Err(err) if err.code == "db.duplicate" => Ok(()),
        Err(err) => Err(err),
    }
}

pub async fn robot_quote(ctx: &Ctx, asked: DealRef) -> Result<()> {
    let deal = deal_row(ctx.handle(), &asked.deal).await?;
    still_open(&deal)?;
    let key = stay_id(&deal.id, &deal.entered_on);
    // A quote the win already attached, or this stay's draft already
    // remembered, is left as it is. A previous stay's draft is not this stay.
    if let Some(current) = deal.quote.as_deref()
        && (current == key || !is_stay_quote(&deal.id, current))
    {
        return Ok(());
    }
    if !ctx.workspace_has("sales") {
        return Err(AppError::new("crm.no_sales"));
    }
    // The draft is found by the stay's key, so a crash after it was written
    // and before the deal remembered it does not write a second one.
    if let Some(found) = xlarge_module_sales::published::quote_id(ctx.handle(), &key).await? {
        point_quote(ctx.handle(), &deal.id, &found).await?;
        if let Some(lead) = deal.lead.as_deref() {
            xlarge_platform::utm::copy(ctx.handle(), "lead", lead, "quote", &found).await?;
        }
        return Ok(());
    }
    let person = salesperson_id(ctx.handle(), &deal.id)
        .await?
        .ok_or_else(|| AppError::new("crm.no_salesperson").on_field("salesperson"))?;
    let quote = draft_stay(ctx, &deal, &person, &key).await?;
    if let Some(lead) = deal.lead.as_deref() {
        xlarge_platform::utm::copy(ctx.handle(), "lead", lead, "quote", &quote).await?;
    }
    point_quote(ctx.handle(), &deal.id, &quote).await?;
    Ok(())
}

/// The record id of one stay's robot write: the deal and the day it entered
/// the stage. Letters and digits only, so it can be a record id. The same
/// stay is the same id (design rule 8).
fn stay_id(deal: &str, entered_on: &str) -> String {
    let day: String = entered_on.chars().filter(|c| c.is_ascii_digit()).collect();
    format!("r{deal}{day}")
}

/// Whether `quote` is a draft this deal's robot wrote for some stay.
fn is_stay_quote(deal: &str, quote: &str) -> bool {
    let prefix = format!("r{deal}");
    let Some(day) = quote.strip_prefix(&prefix) else {
        return false;
    };
    day.len() == 8 && day.bytes().all(|byte| byte.is_ascii_digit())
}
