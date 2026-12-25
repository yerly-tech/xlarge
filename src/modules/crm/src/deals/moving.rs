use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{At, DealRow, Losing, MovingDeal, Stage, StageRobot};
use crate::pipeline;

use super::pipelines::today;
use super::reading::{deal_company, deal_row, shown_row};

const ROBOTS: [&str; 3] = ["remind", "todo", "quote"];

fn the_version_read(deal: &DealRow, id: &str, version: i64) -> Result<()> {
    if deal.version != version {
        return Err(AppError::new("crm.stale")
            .with("id", id)
            .on_field("version"));
    }
    Ok(())
}

pub async fn move_deal(ctx: &Ctx, input: MovingDeal) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &input.id).await?;
    let company = deal_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &input.id, input.version)?;
    if deal.state != "active" {
        return Err(AppError::new("crm.closed").on_field("stage"));
    }
    let stage = pipeline::stage(handle, &input.stage).await?;
    if stage.pipeline != deal.pipeline {
        return Err(AppError::new("crm.stage_other_pipeline").on_field("stage"));
    }
    if pipeline::stage_company(handle, &input.stage).await? != company {
        return Err(AppError::not_found("crm.no_such_stage").on_field("stage"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 stage = type::record('crm_stage', $stage),
                 entered_on = $today, robot_on = NONE, version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("stage", &input.stage)
        .bind("today", today(ctx))
        .run()
        .await?;
    shown_row(ctx, &input.id).await
}

/// Won. The stage stays, so a later reopen is back where it was. Already won
/// is left as it is: a second click does not move the version.
pub async fn win_deal(ctx: &Ctx, at: At) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &at.id).await?;
    let company = deal_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &at.id, at.version)?;
    if deal.state == "won" {
        return Ok(deal);
    }
    if deal.state != "active" {
        return Err(AppError::new("crm.deal_cannot_move").on_field("state"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 state = 'won', lost_reason = NONE, lost_note = NONE,
                 decided_on = $today, version = version + 1
             WHERE version = $version AND state = 'active'
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .run()
        .await?;
    shown_row(ctx, &at.id).await
}

/// Lost, with one of the reasons spec 091 already keeps. A note may come
/// with it. A note alone is refused. Already lost is left as it is.
pub async fn lose_deal(ctx: &Ctx, input: Losing) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &input.id).await?;
    let company = deal_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &input.id, input.version)?;
    if deal.state == "lost" {
        return Ok(deal);
    }
    if deal.state != "active" {
        return Err(AppError::new("crm.deal_cannot_move").on_field("state"));
    }
    let Some(reason) = tidy(input.reason) else {
        return Err(AppError::new("crm.reason_needed").on_field("reason"));
    };
    if !pipeline::reasons(handle)
        .await?
        .iter()
        .any(|known| known.id == reason)
    {
        return Err(AppError::not_found("crm.no_such_reason").on_field("reason"));
    }
    if pipeline::reason_company(handle, &reason).await? != company {
        return Err(AppError::not_found("crm.no_such_reason").on_field("reason"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 state = 'lost',
                 lost_reason = type::record('crm_reason', $reason),
                 lost_note = $note ?? NONE,
                 decided_on = $today, version = version + 1
             WHERE version = $version AND state = 'active'
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("reason", reason)
        .bind("note", tidy(input.note))
        .bind("today", today(ctx))
        .run()
        .await?;
    shown_row(ctx, &input.id).await
}

/// Back to active, in the stage it left. This is a new stay only as far as a
/// move already is: the day it entered becomes today and the robot's mark is
/// cleared. The stage does not change, and nothing is written on the deal.
/// Already active is left as it is.
pub async fn reopen_deal(ctx: &Ctx, at: At) -> Result<DealRow> {
    let handle = ctx.handle();
    let deal = deal_row(handle, &at.id).await?;
    let company = deal_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    the_version_read(&deal, &at.id, at.version)?;
    if deal.state == "active" {
        return Ok(deal);
    }
    if deal.state != "won" && deal.state != "lost" {
        return Err(AppError::new("crm.deal_cannot_move").on_field("state"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 state = 'active', lost_reason = NONE, lost_note = NONE,
                 decided_on = NONE, entered_on = $today, robot_on = NONE,
                 version = version + 1
             WHERE version = $version AND state IN ['won', 'lost']
               AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .run()
        .await?;
    shown_row(ctx, &at.id).await
}

pub async fn set_stage_robot(handle: &Handle, input: StageRobot) -> Result<Stage> {
    let robot = tidy(input.robot).filter(|robot| robot != "none");
    if let Some(robot) = &robot
        && !ROBOTS.contains(&robot.as_str())
    {
        return Err(AppError::new("crm.bad_robot").on_field("robot"));
    }
    let days = input.days;
    if let Some(days) = days
        && days < 0
    {
        return Err(AppError::new("crm.bad_days").on_field("days"));
    }
    if robot.is_some() && days.is_none() {
        return Err(AppError::new("crm.bad_days").on_field("days"));
    }
    let company = pipeline::stage_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    handle
        .guarded(
            "LET $set = (UPDATE type::record('crm_stage', $id) SET
                 days = $days ?? NONE,
                 robot = IF ($robot ?? 'none') = 'none' OR $robot = '' THEN NONE ELSE $robot END,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($set) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("days", days)
        .bind("robot", robot)
        .run()
        .await?;
    pipeline::stage(handle, &input.id).await
}
