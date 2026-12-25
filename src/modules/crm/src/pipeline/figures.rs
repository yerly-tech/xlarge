// ──────────────────────────── the figures ────────────────────────────

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::depth;
use crate::model::{MonthFigure, Pipeline, ReasonFigure, StageFigure};

use super::{SALES, stages};

/// By stage, the active leads' count, worth and weighted worth; won and lost
/// by month for the last twelve; lost by reason.
pub async fn pipeline(ctx: &Ctx) -> Result<Pipeline> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Active {
        stage: String,
        leads: i64,
        worth_kurus: Decimal,
        weighted_kurus: Decimal,
    }
    #[derive(serde::Deserialize, SurrealValue)]
    struct Decided {
        state: String,
        decided_on: Option<String>,
        worth: Decimal,
        reason: Option<String>,
    }
    let places = depth::places(ctx).await?;
    let scale = depth::scale_of(places);
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(stage) AS stage, count() AS leads,
                 math::sum(fn::money_half_up(worth, $places) * <decimal>$scale) AS worth_kurus,
                 math::sum(fn::money_half_up(
                     fn::money_half_up(worth, $places) * <decimal>$scale * likelihood / 100dec, 0
                 )) AS weighted_kurus
             FROM crm_lead
             WHERE state = 'active' AND merged_into = NONE AND {READ_IN_REF}
             GROUP BY stage;
             SELECT state, decided_on, worth,
                 IF lost_reason = NONE THEN NONE ELSE lost_reason.name END AS reason
             FROM crm_lead
             WHERE state != 'active' AND merged_into = NONE AND {READ_IN_REF};",
        ))
        .bind(("places", i64::from(places)))
        .bind(("scale", scale.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let active: Vec<Active> = response.take(0).map_err(AppError::from)?;
    let decided: Vec<Decided> = response.take(1).map_err(AppError::from)?;
    let mut figures = Vec::new();
    let mut worth_total = 0_i64;
    let mut weighted_total = 0_i64;
    for stage in stages(handle)
        .await?
        .into_iter()
        .filter(|stage| stage.pipeline_name.as_deref() == Some(SALES))
        .filter(|stage| !stage.archived || active.iter().any(|lead| lead.stage == stage.id))
    {
        let here = active.iter().find(|lead| lead.stage == stage.id);
        let worth = match here {
            Some(row) => depth::whole_kurus(row.worth_kurus)?,
            None => 0,
        };
        let weighted = match here {
            Some(row) => depth::whole_kurus(row.weighted_kurus)?,
            None => 0,
        };
        worth_total = worth_total
            .checked_add(worth)
            .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
        weighted_total = weighted_total
            .checked_add(weighted)
            .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
        figures.push(StageFigure {
            leads: here.map_or(0, |row| row.leads),
            worth: Decimal::from(worth) / scale,
            weighted: Decimal::from(weighted) / scale,
            id: stage.id,
            name: stage.name,
        });
    }
    let stages = figures;
    let this_month = ctx.today().date;
    let months: Vec<MonthFigure> = (0..12)
        .map(|back| {
            use chrono::Datelike;
            let total =
                this_month.year() * 12 + i32::try_from(this_month.month0()).unwrap_or(0) - back;
            let month = format!(
                "{:04}-{:02}",
                total.div_euclid(12),
                total.rem_euclid(12) + 1
            );
            let in_it = |state: &str| {
                decided
                    .iter()
                    .filter(|lead| {
                        lead.state == state
                            && lead
                                .decided_on
                                .as_deref()
                                .is_some_and(|day| day.starts_with(&month))
                    })
                    .collect::<Vec<_>>()
            };
            MonthFigure {
                won: i64::try_from(in_it("won").len()).unwrap_or(i64::MAX),
                lost: i64::try_from(in_it("lost").len()).unwrap_or(i64::MAX),
                won_worth: in_it("won").iter().map(|lead| lead.worth).sum(),
                id: month.clone(),
                month,
            }
        })
        .collect();
    let mut reasons: Vec<ReasonFigure> = Vec::new();
    for lead in decided.iter().filter(|lead| lead.state == "lost") {
        let reason = lead
            .reason
            .clone()
            .unwrap_or_else(|| "crm.reason.other".into());
        match reasons.iter_mut().find(|figure| figure.reason == reason) {
            Some(found) => found.lost += 1,
            None => reasons.push(ReasonFigure {
                id: reason.clone(),
                reason,
                lost: 1,
            }),
        }
    }
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    Ok(Pipeline {
        worth: Decimal::from(worth_total) / scale,
        weighted: Decimal::from(weighted_total) / scale,
        stages,
        months,
        reasons,
        currency: base,
    })
}
