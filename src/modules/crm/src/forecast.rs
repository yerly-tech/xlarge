//! The forecast by expected close (spec 196).
//!
//! Active leads with an expected closing day are counted in the month that
//! day falls in, per salesperson and per team. A person may be in more than
//! one team, and then that lead speaks for each of them: the rows are a
//! breakdown and the totals at the foot are counted from the leads once.
//! Expected revenue is the lead's worth; the weighted figure is that worth
//! times its likelihood, in whole minor currency units, half up. A lead nobody assigned has
//! no salesperson and no team, and is still counted.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::depth;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForecastRow {
    /// `YYYY-MM`, the month of the expected closing day.
    pub month: String,
    pub salesperson: Option<String>,
    pub team: Option<String>,
    pub leads: i64,
    pub worth_kurus: i64,
    pub weighted_kurus: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forecast {
    #[serde(rename = "items")]
    pub rows: Vec<ForecastRow>,
    pub leads: i64,
    pub worth_kurus: i64,
    pub weighted_kurus: i64,
    pub currency: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct LeadRow {
    closes_on: String,
    worth: Decimal,
    likelihood: i64,
    salesperson: Option<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct TeamRow {
    team: String,
    member: Option<String>,
}

#[derive(Default)]
struct Acc {
    leads: i64,
    worth_kurus: i64,
    weighted_kurus: i64,
}

/// Group the leads the way the screen shows them. Pure, so the arithmetic is
/// proved without a database.
/// Amounts are whole minor units at `places`.
fn group(
    leads: Vec<LeadRow>,
    teams: Vec<TeamRow>,
    places: u32,
) -> Result<(Vec<ForecastRow>, i64, i64, i64)> {
    let mut by_member: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in teams {
        if let Some(member) = row.member {
            by_member.entry(member).or_default().push(row.team);
        }
    }
    let mut grouped: BTreeMap<(String, String, String), Acc> = BTreeMap::new();
    let mut total = Acc::default();
    for lead in leads {
        let Some(month) = lead.closes_on.get(0..7) else {
            continue;
        };
        let worth = depth::kurus_of(lead.worth, places)?;
        let weighted = depth::weighted_kurus(lead.worth, lead.likelihood, places)?;
        total.leads += 1;
        total.worth_kurus = total
            .worth_kurus
            .checked_add(worth)
            .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
        total.weighted_kurus = total
            .weighted_kurus
            .checked_add(weighted)
            .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
        let salesperson = lead.salesperson.unwrap_or_default();
        let names = by_member
            .get(&salesperson)
            .cloned()
            .unwrap_or_else(|| vec![String::new()]);
        for team in names {
            let acc = grouped
                .entry((month.to_string(), salesperson.clone(), team))
                .or_default();
            acc.leads += 1;
            acc.worth_kurus = acc
                .worth_kurus
                .checked_add(worth)
                .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
            acc.weighted_kurus = acc
                .weighted_kurus
                .checked_add(weighted)
                .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
        }
    }
    let rows = grouped
        .into_iter()
        .map(|((month, salesperson, team), acc)| ForecastRow {
            month,
            salesperson: if salesperson.is_empty() {
                None
            } else {
                Some(salesperson)
            },
            team: if team.is_empty() { None } else { Some(team) },
            leads: acc.leads,
            worth_kurus: acc.worth_kurus,
            weighted_kurus: acc.weighted_kurus,
        })
        .collect();
    Ok((rows, total.leads, total.worth_kurus, total.weighted_kurus))
}

pub async fn forecast(ctx: &Ctx) -> Result<Forecast> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT closes_on, worth, likelihood,
                 IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson
             FROM crm_lead
             WHERE state = 'active' AND merged_into = NONE AND closes_on != NONE
               AND {READ_IN_REF};
             SELECT team.name AS team, record::id(user) AS member
             FROM crm_team_member WHERE team.archived = false AND {READ_IN_REF};",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut leads: Vec<LeadRow> = response.take(0).map_err(AppError::from)?;
    let mut teams: Vec<TeamRow> = response.take(1).map_err(AppError::from)?;
    for lead in &mut leads {
        if let Some(person) = lead.salesperson.clone() {
            lead.salesperson = Some(crate::pipeline::email_of(handle, &person).await?);
        }
    }
    for team in &mut teams {
        if let Some(person) = team.member.clone() {
            team.member = Some(crate::pipeline::email_of(handle, &person).await?);
        }
    }
    let (rows, leads_count, worth_kurus, weighted_kurus) =
        group(leads, teams, depth::places(ctx).await?)?;
    let currency = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    Ok(Forecast {
        rows,
        leads: leads_count,
        worth_kurus,
        weighted_kurus,
        currency,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lead(month: &str, worth: &str, likelihood: i64, seller: Option<&str>) -> LeadRow {
        LeadRow {
            closes_on: format!("{month}-15"),
            worth: Decimal::from_str_exact(worth).expect("a number"),
            likelihood,
            salesperson: seller.map(str::to_string),
        }
    }

    #[test]
    fn expected_revenue_is_grouped_by_month_person_and_team() {
        let (rows, leads, worth, weighted) = group(
            vec![
                lead("2026-11", "100.00", 50, Some("a@example.com")),
                lead("2026-11", "50.00", 100, Some("a@example.com")),
                lead("2026-12", "10.00", 25, Some("b@example.com")),
            ],
            vec![TeamRow {
                team: "East".into(),
                member: Some("a@example.com".into()),
            }],
            2,
        )
        .expect("a forecast");
        assert_eq!(leads, 3);
        assert_eq!(worth, 16000);
        assert_eq!(weighted, 5000 + 5000 + 250);
        assert_eq!(rows.len(), 2);
        let november = rows
            .iter()
            .find(|row| row.month == "2026-11" && row.team.as_deref() == Some("East"))
            .expect("the east row");
        assert_eq!(november.leads, 2);
        assert_eq!(november.worth_kurus, 15000);
        assert_eq!(november.weighted_kurus, 10000);
        let december = rows
            .iter()
            .find(|row| row.month == "2026-12")
            .expect("the december row");
        assert_eq!(december.salesperson.as_deref(), Some("b@example.com"));
        assert_eq!(december.team, None);
    }

    #[test]
    fn a_lead_in_two_teams_counts_once_at_the_foot() {
        let (rows, leads, worth, _) = group(
            vec![lead("2026-11", "20.00", 50, Some("a@example.com"))],
            vec![
                TeamRow {
                    team: "East".into(),
                    member: Some("a@example.com".into()),
                },
                TeamRow {
                    team: "West".into(),
                    member: Some("a@example.com".into()),
                },
            ],
            2,
        )
        .expect("a forecast");
        assert_eq!(rows.len(), 2);
        assert_eq!(leads, 1);
        assert_eq!(worth, 2000);
    }
}
