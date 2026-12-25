//! Assignment, monthly recurring revenue and the won/lost report (spec 178, A36).
//!
//! A rule names a team and, optionally, a region. Rules are tried in the
//! order the user gave them (the sequence, then the id). The first one that
//! matches wins. A rule with no region matches every lead and deal, including
//! one that names no region. A rule that names a region matches only that
//! region. An archived team is skipped.
//!
//! The team's members are taken in the order they were named. Each assignment
//! takes the next one and remembers the place, so the following assignment
//! continues the turn. Two teams keep two turns.
//!
//! Monthly revenue is an amount the person types, stored in whole minor units
//! of the workspace's currency with the places they were counted at. It
//! is not the deal amount and it is not that amount divided by twelve. The
//! report adds it for won deals only. The won/lost report is a different
//! figure: the lead's worth or the deal's amount, also in whole minor currency units, grouped
//! by stage and lost reason over the days they were decided.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND_REF, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::i18n::fold_key;
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{read, tidy};

use crate::deals;
use crate::merge;
use crate::model::{Deal, Lead};
use crate::pipeline;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: String,
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTeam {
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: String,
    pub sequence: i64,
    pub region: Option<String>,
    pub team: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRule {
    pub sequence: i64,
    pub region: Option<String>,
    pub team: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Assign {
    pub id: String,
    pub version: i64,
    pub region: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecurringDraft {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub monthly: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Recurring {
    pub id: String,
    pub version: i64,
    pub monthly_kurus: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mrr {
    pub monthly_kurus: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Span {
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub kind: String,
    pub stage: String,
    pub reason: Option<String>,
    pub won: i64,
    pub lost: i64,
    pub won_kurus: i64,
    pub lost_kurus: i64,
}

#[derive(Clone)]
struct Candidate {
    sequence: i64,
    id: String,
    region: Option<String>,
    team: String,
    company: String,
    open: bool,
}

fn region_of(text: Option<String>) -> Result<Option<String>> {
    match tidy(text) {
        None => Ok(None),
        Some(text) if text.chars().count() > 40 => {
            Err(AppError::new("crm.region_long").on_field("region"))
        }
        Some(text) => Ok(Some(text)),
    }
}

fn matches_region(rule: &Option<String>, asked: Option<&str>) -> bool {
    match rule {
        None => true,
        Some(want) => asked.is_some_and(|got| fold_key(got) == fold_key(want)),
    }
}

/// The first open rule in list order whose region matches.
fn chosen(mut rules: Vec<Candidate>, region: Option<&str>) -> Option<Candidate> {
    rules.retain(|rule| rule.open);
    rules.sort_by(|left, right| {
        left.sequence
            .cmp(&right.sequence)
            .then(left.id.cmp(&right.id))
    });
    let asked = region.filter(|text| !text.trim().is_empty());
    rules
        .into_iter()
        .find(|rule| matches_region(&rule.region, asked))
}

/// How many places this module's amounts have: the workspace's own currency's.
pub(crate) async fn places(ctx: &Ctx) -> Result<u32> {
    xlarge_platform::money::base_places(ctx, xlarge_module_sales::published::places_of).await
}

/// Ten to the `places`: how many minor units one of the currency has.
pub(crate) fn scale_of(places: u32) -> Decimal {
    Decimal::from(10_i64.pow(places.min(8)))
}

/// An amount as whole minor units at `places`, half up.
pub(crate) fn kurus_of(amount: Decimal, places: u32) -> Result<i64> {
    let rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    rounded
        .checked_mul(scale_of(places))
        .and_then(|minor| minor.to_i64())
        .ok_or_else(|| AppError::new("crm.amount_overflow"))
}

/// Whole minor units a deal keeps, counted at `kept` places, at `places`. One
/// written before the places were recorded was counted at two.
pub(crate) fn kept_at(minor: i64, kept: Option<i64>, places: u32) -> Result<i64> {
    let kept = kept.and_then(|kept| u32::try_from(kept).ok()).unwrap_or(2);
    if kept == places {
        return Ok(minor);
    }
    kurus_of(Decimal::from(minor) / scale_of(kept), places)
}

pub(crate) fn whole_kurus(amount: Decimal) -> Result<i64> {
    if !amount.fract().is_zero() {
        return Err(AppError::new("crm.amount_overflow"));
    }
    amount
        .to_i64()
        .ok_or_else(|| AppError::new("crm.amount_overflow"))
}

/// One lead's worth in whole minor units at `places`, weighted and rounded half
/// up to one of them.
pub(crate) fn weighted_kurus(worth: Decimal, likelihood: i64, places: u32) -> Result<i64> {
    let worth = kurus_of(worth, places)?;
    Decimal::from(worth)
        .checked_mul(Decimal::from(likelihood))
        .and_then(|raw| raw.checked_div(Decimal::ONE_HUNDRED))
        .map(|raw| raw.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero))
        .and_then(|rounded| rounded.to_i64())
        .ok_or_else(|| AppError::new("crm.amount_overflow"))
}

fn team_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::new("crm.team_name").on_field("name"));
    }
    Ok(name.to_string())
}

fn day(text: &str, field: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("crm.bad_day").on_field(field))
}

#[derive(Deserialize, SurrealValue)]
struct RuleRow {
    id: String,
    sequence: i64,
    region: Option<String>,
    team: String,
    company_ref: String,
    team_archived: bool,
}

async fn live_rules(handle: &Handle) -> Result<Vec<Candidate>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, sequence, region,
             record::id(team) AS team, team.archived AS team_archived,
             record::id(company_ref ?? type::record('company', 'the')) AS company_ref
             FROM crm_assign_rule WHERE archived = false AND {READ_IN_REF}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RuleRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| Candidate {
            sequence: row.sequence,
            id: row.id,
            region: row.region,
            team: row.team,
            company: row.company_ref,
            open: !row.team_archived,
        })
        .collect())
}

#[derive(Deserialize, SurrealValue)]
struct Archived {
    archived: bool,
    company_ref: String,
}

async fn live_team(handle: &Handle, id: &str) -> Result<String> {
    if id.trim().is_empty() {
        return Err(AppError::not_found("crm.no_such_team").on_field("team"));
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT archived, record::id(company_ref ?? type::record('company', 'the')) AS company_ref
             FROM type::record('crm_team', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Archived> = response.take(0).map_err(AppError::from)?;
    match row {
        None => Err(AppError::not_found("crm.no_such_team").on_field("team")),
        Some(row) if row.archived => Err(AppError::new("crm.team_archived").on_field("team")),
        Some(row) => Ok(row.company_ref),
    }
}

pub async fn save_team(handle: &Handle, input: NewTeam) -> Result<Team> {
    let name = team_name(&input.name)?;
    let company = company::write_company(handle, None)?;
    let mut seen = Vec::new();
    let mut members = Vec::new();
    for (sequence, email) in input.members.iter().enumerate() {
        let user = pipeline::person(handle, email, "members").await?;
        if seen.contains(&user) {
            return Err(AppError::new("crm.team_member").on_field("members"));
        }
        seen.push(user.clone());
        members.push(serde_json::json!({ "user": user, "sequence": sequence as i64 }));
    }
    if members.is_empty() {
        return Err(AppError::new("crm.team_empty").on_field("members"));
    }
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE id FROM crm_team
             WHERE name = $name AND company_ref = type::record('company', $company) LIMIT 1",
        )
        .bind(("name", name.clone()))
        .bind(("company", company.clone()))
        .await
        .map_err(AppError::from)?;
    let taken: Option<String> = response.take(0).map_err(AppError::from)?;
    if taken.is_some() {
        return Err(AppError::conflict("crm.team_taken").on_field("name"));
    }
    let id = ids::new_id();
    let saved = handle
        .guarded(
            "CREATE type::record('crm_team', $id) SET
                 company_ref = type::record('company', $company), name = $name;
             FOR $member IN $members {
                 CREATE crm_team_member SET
                     company_ref = type::record('company', $company),
                     team = type::record('crm_team', $id),
                     user = type::record('app_user', $member.user),
                     sequence = <int>$member.sequence;
             };",
        )
        .bind("company", company)
        .bind("id", id.clone())
        .bind("name", name.clone())
        .bind("members", members)
        .run()
        .await;
    if let Err(err) = saved {
        if err.code == "db.duplicate" {
            return Err(AppError::conflict("crm.team_taken").on_field("name"));
        }
        return Err(err);
    }
    let members = member_emails(handle, &id).await?;
    Ok(Team { id, name, members })
}

#[derive(Deserialize, SurrealValue)]
struct EmailRow {
    email: String,
}

async fn member_emails(handle: &Handle, id: &str) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(user) AS email FROM crm_team_member
             WHERE team = type::record('crm_team', $id) AND {READ_IN_REF}
             ORDER BY sequence ASC, id ASC"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<EmailRow> = response.take(0).map_err(AppError::from)?;
    let mut emails = Vec::with_capacity(rows.len());
    for row in rows {
        emails.push(pipeline::email_of(handle, &row.email).await?);
    }
    Ok(emails)
}

pub async fn teams(handle: &Handle) -> Result<Vec<Team>> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        name: String,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name FROM crm_team
             WHERE archived = false AND {READ_IN_REF} ORDER BY name"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(Team {
            members: member_emails(handle, &row.id).await?,
            id: row.id,
            name: row.name,
        });
    }
    Ok(out)
}

pub async fn save_rule(handle: &Handle, input: NewRule) -> Result<Rule> {
    let region = region_of(input.region)?;
    let team = input.team.trim().to_string();
    let company = live_team(handle, &team).await?;
    company::write_company(handle, Some(&company))?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('crm_assign_rule', $id) SET
                 company_ref = type::record('company', $company),
                 sequence = <int>$sequence,
                 region = $region ?? NONE,
                 team = type::record('crm_team', $team);",
        )
        .bind("company", company)
        .bind("id", id.clone())
        .bind("sequence", input.sequence)
        .bind("region", region.clone())
        .bind("team", team.clone())
        .run()
        .await?;
    Ok(Rule {
        id,
        sequence: input.sequence,
        region,
        team,
    })
}

pub async fn rules(handle: &Handle) -> Result<Vec<Rule>> {
    let mut rows = live_rules(handle).await?;
    rows.sort_by(|left, right| {
        left.sequence
            .cmp(&right.sequence)
            .then(left.id.cmp(&right.id))
    });
    Ok(rows
        .into_iter()
        .map(|row| Rule {
            id: row.id,
            sequence: row.sequence,
            region: row.region,
            team: row.team,
        })
        .collect())
}

pub async fn assign_lead(ctx: &Ctx, input: Assign) -> Result<Lead> {
    let region = region_of(input.region)?;
    let lead = pipeline::lead(ctx, input.id.trim()).await?;
    let company = pipeline::lead_company(ctx.handle(), &lead.row.id).await?;
    company::write_company(ctx.handle(), Some(&company))?;
    merge::refuse_merged(&lead.row.id, &lead.row.merged_into)?;
    if lead.row.version != input.version {
        return Err(AppError::new("crm.stale").on_field("version"));
    }
    let Some(rule) = chosen(live_rules(ctx.handle()).await?, region.as_deref()) else {
        return Err(AppError::new("crm.no_assign_rule").on_field("region"));
    };
    if rule.company != company {
        return Err(AppError::new("crm.no_assign_rule").on_field("region"));
    }
    ctx.handle()
        .guarded(
            "LET $members = (SELECT VALUE record::id(user) FROM crm_team_member \
             WHERE team = type::record('crm_team', $team)
               AND company_ref = type::record('company', $company)
             ORDER BY sequence ASC, id ASC);
             LET $n = array::len($members);
             IF $n = 0 { THROW '{\"code\":\"crm.team_empty\",\"field\":\"team\"}' };
             LET $at = type::record('crm_assign_turn', $team).at ?? 0;
             LET $who = $members[type::int($at % $n)];
             LET $moved = (UPDATE type::record('crm_lead', $id) SET
                 region = $region ?? NONE,
                 salesperson = type::record('app_user', $who),
                 version = version + 1
                 WHERE version = $version
                   AND company_ref = type::record('company', $company)
                 RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };
             UPSERT type::record('crm_assign_turn', $team)
                 SET company_ref = type::record('company', $company), at = type::int($at) + 1;",
        )
        .bind("company", company)
        .bind("team", rule.team)
        .bind("id", lead.row.id.clone())
        .bind("version", input.version)
        .bind("region", region)
        .run()
        .await?;
    pipeline::lead(ctx, &lead.row.id).await
}

pub async fn assign_deal(ctx: &Ctx, input: Assign) -> Result<Deal> {
    let region = region_of(input.region)?;
    let deal = deals::deal(ctx, input.id.trim()).await?;
    let company = deals::deal_company(ctx.handle(), &deal.row.id).await?;
    company::write_company(ctx.handle(), Some(&company))?;
    if deal.row.version != input.version {
        return Err(AppError::new("crm.stale").on_field("version"));
    }
    let Some(rule) = chosen(live_rules(ctx.handle()).await?, region.as_deref()) else {
        return Err(AppError::new("crm.no_assign_rule").on_field("region"));
    };
    if rule.company != company {
        return Err(AppError::new("crm.no_assign_rule").on_field("region"));
    }
    ctx.handle()
        .guarded(
            "LET $members = (SELECT VALUE record::id(user) FROM crm_team_member \
             WHERE team = type::record('crm_team', $team)
               AND company_ref = type::record('company', $company)
             ORDER BY sequence ASC, id ASC);
             LET $n = array::len($members);
             IF $n = 0 { THROW '{\"code\":\"crm.team_empty\",\"field\":\"team\"}' };
             LET $at = type::record('crm_assign_turn', $team).at ?? 0;
             LET $who = $members[type::int($at % $n)];
             LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 region = $region ?? NONE,
                 salesperson = type::record('app_user', $who),
                 version = version + 1
                 WHERE version = $version
                   AND company_ref = type::record('company', $company)
                 RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };
             UPSERT type::record('crm_assign_turn', $team)
                 SET company_ref = type::record('company', $company), at = type::int($at) + 1;",
        )
        .bind("company", company)
        .bind("team", rule.team)
        .bind("id", deal.row.id.clone())
        .bind("version", input.version)
        .bind("region", region)
        .run()
        .await?;
    deals::deal(ctx, &deal.row.id).await
}

pub async fn set_recurring(ctx: &Ctx, input: RecurringDraft) -> Result<Recurring> {
    let places = places(ctx).await?;
    let monthly = match input.monthly {
        Some(amount) if amount < Decimal::ZERO => {
            return Err(AppError::new("crm.bad_mrr").on_field("monthly"));
        }
        Some(amount) => Some(kurus_of(amount, places)?),
        None => None,
    };
    let deal = deals::deal(ctx, input.id.trim()).await?;
    let company = deals::deal_company(ctx.handle(), &deal.row.id).await?;
    company::write_company(ctx.handle(), Some(&company))?;
    if deal.row.version != input.version {
        return Err(AppError::new("crm.stale").on_field("version"));
    }
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('crm_deal', $id) SET
                 monthly_kurus = $monthly ?? NONE,
                 monthly_places = IF $monthly = NONE OR $monthly = NULL THEN NONE ELSE $places END,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", deal.row.id.clone())
        .bind("version", input.version)
        .bind("monthly", monthly)
        .bind("places", i64::from(places))
        .run()
        .await?;
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, version, monthly_kurus
             FROM type::record('crm_deal', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", deal.row.id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Recurring> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("crm.no_such_deal"))
}

pub async fn mrr(ctx: &Ctx) -> Result<Mrr> {
    #[derive(Deserialize, SurrealValue)]
    struct Kept {
        monthly_kurus: i64,
        monthly_places: Option<i64>,
    }
    let places = places(ctx).await?;
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT monthly_kurus, monthly_places FROM crm_deal
             WHERE state = 'won' AND monthly_kurus != NONE AND {READ_IN_REF}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Kept> = response.take(0).map_err(AppError::from)?;
    let mut monthly_kurus = 0i64;
    for row in rows {
        monthly_kurus = monthly_kurus
            .checked_add(kept_at(row.monthly_kurus, row.monthly_places, places)?)
            .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
    }
    Ok(Mrr { monthly_kurus })
}

#[derive(Deserialize, SurrealValue)]
struct MoneyRow {
    stage: String,
    reason: Option<String>,
    state: String,
    amount: Decimal,
}

struct Acc {
    won: i64,
    lost: i64,
    won_kurus: i64,
    lost_kurus: i64,
}

fn fold(
    into: &mut BTreeMap<(String, String, String), Acc>,
    kind: &str,
    rows: Vec<MoneyRow>,
    places: u32,
) -> Result<()> {
    for row in rows {
        let kurus = kurus_of(row.amount, places)?;
        let key = (
            kind.to_string(),
            row.stage,
            row.reason.clone().unwrap_or_default(),
        );
        let acc = into.entry(key).or_insert(Acc {
            won: 0,
            lost: 0,
            won_kurus: 0,
            lost_kurus: 0,
        });
        match row.state.as_str() {
            "won" => {
                acc.won = acc
                    .won
                    .checked_add(1)
                    .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
                acc.won_kurus = acc
                    .won_kurus
                    .checked_add(kurus)
                    .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
            }
            "lost" => {
                acc.lost = acc
                    .lost
                    .checked_add(1)
                    .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
                acc.lost_kurus = acc
                    .lost_kurus
                    .checked_add(kurus)
                    .ok_or_else(|| AppError::new("crm.amount_overflow"))?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub async fn outcomes(ctx: &Ctx, start: &str, end: &str) -> Result<Vec<Outcome>> {
    let handle = ctx.handle();
    let start = day(start, "start")?;
    let end = day(end, "end")?;
    if start > end {
        return Err(AppError::new("crm.outcome_range").on_field("end"));
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(stage) AS stage,
                 IF lost_reason = NONE THEN NONE ELSE record::id(lost_reason) END AS reason,
                 state, amount FROM crm_deal
             WHERE state IN ['won', 'lost'] AND decided_on != NONE
               AND decided_on >= $start AND decided_on <= $end {READ_AND_REF};
             SELECT record::id(stage) AS stage,
                 IF lost_reason = NONE THEN NONE ELSE record::id(lost_reason) END AS reason,
                 state, worth AS amount FROM crm_lead
             WHERE state IN ['won', 'lost'] AND merged_into = NONE AND decided_on != NONE
               AND decided_on >= $start AND decided_on <= $end {READ_AND_REF}"
        ))
        .bind(("start", start))
        .bind(("end", end))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let deals: Vec<MoneyRow> = response.take(0).map_err(AppError::from)?;
    let leads: Vec<MoneyRow> = response.take(1).map_err(AppError::from)?;
    let mut grouped = BTreeMap::new();
    let places = places(ctx).await?;
    fold(&mut grouped, "deal", deals, places)?;
    fold(&mut grouped, "lead", leads, places)?;
    Ok(grouped
        .into_iter()
        .map(|((kind, stage, reason), acc)| Outcome {
            kind,
            stage,
            reason: if reason.is_empty() {
                None
            } else {
                Some(reason)
            },
            won: acc.won,
            lost: acc.lost,
            won_kurus: acc.won_kurus,
            lost_kurus: acc.lost_kurus,
        })
        .collect())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.set_team",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save an assignment team and the order its members take turns",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&save_team(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.teams",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The assignment teams and their members, in turn order",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { out(&teams(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "crm.set_assign_rule",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save an assignment rule: its place in the list, a region and a team",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&save_rule(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.assign_rules",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The assignment rules, in the order a match uses",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { out(&rules(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "crm.assign_lead",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a lead the next person of the team its region matches",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&assign_lead(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.assign_deal",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a deal the next person of the team its region matches",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&assign_deal(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.set_recurring",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set or clear a deal's monthly recurring amount",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&set_recurring(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "crm.mrr",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Monthly recurring revenue of won deals, in whole kurus",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { out(&mrr(&ctx).await?) }),
        },
        ActionDef {
            name: "crm.outcomes",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Won and lost counts and amounts by stage and reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let span: Span = read(input)?;
                    out(&outcomes(&ctx, &span.start, &span.end).await?)
                })
            },
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    use super::*;

    fn rule(sequence: i64, id: &str, region: Option<&str>, team: &str) -> Candidate {
        Candidate {
            sequence,
            id: id.into(),
            region: region.map(str::to_string),
            team: team.into(),
            company: "the".into(),
            open: true,
        }
    }

    #[test]
    fn the_first_rule_in_list_order_wins() {
        let rules = vec![
            rule(20, "b", None, "west"),
            rule(10, "a", Some("TR"), "east"),
        ];
        assert_eq!(chosen(rules.clone(), Some("tr")).unwrap().team, "east");
        assert_eq!(chosen(rules.clone(), Some("DE")).unwrap().team, "west");
        assert_eq!(chosen(rules, None).unwrap().team, "west");

        // An earlier catch-all wins even when a later rule names the region.
        let early = vec![
            rule(5, "c", None, "west"),
            rule(10, "a", Some("TR"), "east"),
        ];
        assert_eq!(chosen(early, Some("TR")).unwrap().team, "west");
    }

    #[test]
    fn monthly_revenue_is_whole_kurus() {
        assert_eq!(
            kurus_of(Decimal::from_str_exact("30.00").unwrap(), 2).unwrap(),
            3000
        );
        for (places, minor) in [(0, 26), (2, 2551), (3, 25505)] {
            assert_eq!(
                kurus_of(Decimal::from_str_exact("25.505").unwrap(), places).unwrap(),
                minor
            );
        }
    }

    #[test]
    fn what_a_deal_keeps_is_read_at_the_currency_s_places() {
        // Yen written at hundredths before the places were recorded.
        assert_eq!(kept_at(123_400, None, 0).unwrap(), 1234);
        assert_eq!(kept_at(1234, Some(0), 0).unwrap(), 1234);
        assert_eq!(kept_at(123, None, 3).unwrap(), 1230);
        assert_eq!(kept_at(1234, Some(3), 3).unwrap(), 1234);
        assert_eq!(kept_at(3000, None, 2).unwrap(), 3000);
        assert_eq!(kept_at(3000, Some(2), 2).unwrap(), 3000);
    }

    #[test]
    fn weighted_value_rounds_each_lead_half_up_to_one_kurus() {
        let half = weighted_kurus(Decimal::from_str_exact("0.01").unwrap(), 50, 2).unwrap();
        let other_half = weighted_kurus(Decimal::from_str_exact("0.02").unwrap(), 25, 2).unwrap();
        assert_eq!((half, other_half), (1, 1));
        assert_eq!(half + other_half, 2, "two half-kurus results are not one");
        assert_eq!(
            weighted_kurus(Decimal::MAX, 100, 2)
                .expect_err("an unrepresentable amount is refused")
                .code,
            "crm.amount_overflow"
        );
    }
}
