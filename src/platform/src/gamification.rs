//! Goals, challenges, badges and a leaderboard (spec 178).
//!
//! A goal measures a count or a sum of a model the person may read. A
//! challenge scores a team between two days. A scheduled job writes the
//! scores on the workspace clock, and a badge is given once. After the
//! period the scores stay where they are. A company-tagged model is scored
//! as that person, and a decimal sum is whole cents of the lira.

use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity::{self, Principal};
use crate::permission;
use crate::registry::{ActionDef, ActionKind, unchanged};

/// What saving a goal and its challenge sends.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Put {
    goal: GoalIn,
    challenge: ChallengeIn,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GoalIn {
    name: String,
    model: String,
    measure: String,
    #[serde(default)]
    sum_field: Option<String>,
    who_field: String,
    #[serde(default)]
    who_record: bool,
    #[serde(default)]
    on_field: Option<String>,
    #[serde(default)]
    filter_field: Option<String>,
    #[serde(default)]
    filter_equals: Option<String>,
    target: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChallengeIn {
    name: String,
    starts: String,
    ends: String,
    members: Vec<String>,
    #[serde(default)]
    badge: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BoardIn {
    challenge: String,
}

struct GoalRow {
    model: String,
    measure: String,
    sum_field: Option<String>,
    who_field: String,
    who_record: bool,
    on_field: Option<String>,
    filter_field: Option<String>,
    filter_equals: Option<String>,
    target: i64,
}

/// The actions. The job is `gamification.compute`.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "gamification.put",
            permission: "gamification.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save a goal and a challenge for a team",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { put(&ctx, input).await }),
        },
        ActionDef {
            name: "gamification.board",
            permission: "gamification.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The leaderboard of a challenge, highest first",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { board(&ctx, input).await }),
        },
        ActionDef {
            name: "gamification.compute",
            permission: "gamification.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Score the challenges that are open today",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { compute(&ctx).await }),
        },
    ]
}

async fn put(ctx: &Ctx, input: Value) -> Result<Value> {
    let body: Put = crate::wire::read(input)?;
    let goal = &body.goal;
    let name = tidy_name(&goal.name, "name")?;
    let model = word(&goal.model, "model")?;
    let measure = measure_of(&goal.measure)?;
    let sum_field = match measure {
        "sum" => Some(word(goal.sum_field.as_deref().unwrap_or(""), "sumField")?),
        _ => None,
    };
    let who_field = word(&goal.who_field, "whoField")?;
    let on_field = optional_word(goal.on_field.clone(), "onField")?;
    let filter_field = optional_word(goal.filter_field.clone(), "filterField")?;
    let filter_equals = optional_text(goal.filter_equals.clone(), "filterEquals")?;
    if filter_field.is_some() != filter_equals.is_some() {
        return Err(AppError::new("gamification.needs_field").on_field("filterField"));
    }
    if goal.target <= 0 {
        return Err(AppError::new("gamification.bad_target").on_field("target"));
    }
    let challenge_name = tidy_name(&body.challenge.name, "name")?;
    let starts = a_day(&body.challenge.starts, "starts")?;
    let ends = a_day(&body.challenge.ends, "ends")?;
    if starts > ends {
        return Err(AppError::new("gamification.bad_period").on_field("starts"));
    }
    let members = members_of(&body.challenge.members)?;
    for member in &members {
        if identity::get_by_id(ctx.handle(), member).await.is_err() {
            return Err(AppError::new("gamification.not_a_member").on_field("members"));
        }
    }
    let badge_name = match body.challenge.badge.as_deref() {
        Some(text) => Some(tidy_name(text, "badge")?),
        None => None,
    };

    let goal_id = crate::ids::new_id();
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('goal', $id) SET
                 name = $name, model = $model, measure = $measure,
                 sum_field = $sum_field, who_field = $who_field, who_record = $who_record,
                 on_field = $on_field, filter_field = $filter_field,
                 filter_equals = $filter_equals, target = $target",
        )
        .bind(("id", goal_id.clone()))
        .bind(("name", name))
        .bind(("model", model))
        .bind(("measure", measure.to_string()))
        .bind(("sum_field", sum_field))
        .bind(("who_field", who_field))
        .bind(("who_record", goal.who_record))
        .bind(("on_field", on_field))
        .bind(("filter_field", filter_field))
        .bind(("filter_equals", filter_equals))
        .bind(("target", goal.target))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;

    let badge_id = match badge_name {
        Some(badge) => {
            let id = crate::ids::new_id();
            ctx.handle()
                .conn()
                .query("CREATE type::record('goal_badge', $id) SET name = $name")
                .bind(("id", id.clone()))
                .bind(("name", badge))
                .await
                .and_then(|response| response.check())
                .map_err(AppError::from)?;
            Some(id)
        }
        None => None,
    };

    let challenge_id = crate::ids::new_id();
    if let Some(badge) = &badge_id {
        ctx.handle()
            .conn()
            .query(
                "CREATE type::record('challenge', $id) SET
                     name = $name, goal = type::record('goal', $goal),
                     starts = $starts, ends = $ends,
                     earned = type::record('goal_badge', $badge)",
            )
            .bind(("id", challenge_id.clone()))
            .bind(("name", challenge_name))
            .bind(("goal", goal_id.clone()))
            .bind(("starts", starts))
            .bind(("ends", ends))
            .bind(("badge", badge.clone()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    } else {
        ctx.handle()
            .conn()
            .query(
                "CREATE type::record('challenge', $id) SET
                     name = $name, goal = type::record('goal', $goal),
                     starts = $starts, ends = $ends",
            )
            .bind(("id", challenge_id.clone()))
            .bind(("name", challenge_name))
            .bind(("goal", goal_id.clone()))
            .bind(("starts", starts))
            .bind(("ends", ends))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    }

    for member in &members {
        ctx.handle()
            .conn()
            .query(
                "CREATE challenge_member SET
                     challenge = type::record('challenge', $challenge),
                     person = type::record('app_user', $person)",
            )
            .bind(("challenge", challenge_id.clone()))
            .bind(("person", member.clone()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    }

    Ok(json!({
        "goal": goal_id,
        "challenge": challenge_id,
        "badge": badge_id,
    }))
}

async fn board(ctx: &Ctx, input: Value) -> Result<Value> {
    let body: BoardIn = crate::wire::read(input)?;
    let challenge = body.challenge.trim();
    if challenge.is_empty() {
        return Err(AppError::new("gamification.no_such").on_field("challenge"));
    }
    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT name FROM type::record('challenge', $id)")
        .bind(("id", challenge.to_string()))
        .await
        .map_err(AppError::from)?;
    let names: Vec<Value> = found.take(0).map_err(AppError::from)?;
    if names.is_empty() || text_at(&names[0], "name").is_empty() {
        return Err(AppError::not_found("gamification.no_such"));
    }

    let mut scores = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(person) AS person, value FROM score
             WHERE challenge = type::record('challenge', $id)",
        )
        .bind(("id", challenge.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Value> = scores.take(0).map_err(AppError::from)?;
    rows.sort_by(|one, other| {
        let value = whole(other.get("value")).cmp(&whole(one.get("value")));
        value.then_with(|| text_at(one, "person").cmp(&text_at(other, "person")))
    });
    let mut placed = Vec::new();
    for row in rows {
        let person = text_at(&row, "person");
        let name = identity::get_by_id(ctx.handle(), &person)
            .await
            .map(|user| user.name)
            .unwrap_or_default();
        placed.push(json!({
            "person": person,
            "name": name,
            "value": whole(row.get("value")),
        }));
    }

    let mut awards = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(person) AS person, name FROM goal_award
             WHERE challenge = type::record('challenge', $id)",
        )
        .bind(("id", challenge.to_string()))
        .await
        .map_err(AppError::from)?;
    let badges: Vec<Value> = awards.take(0).map_err(AppError::from)?;
    Ok(json!({
        "name": text_at(&names[0], "name"),
        "rows": placed,
        "badges": badges,
    }))
}

async fn compute(ctx: &Ctx) -> Result<Value> {
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let mut listed = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(goal) AS goal, starts, ends
             FROM challenge",
        )
        .await
        .map_err(AppError::from)?;
    let challenges: Vec<Value> = listed.take(0).map_err(AppError::from)?;
    // An empty link is no badge. `record::id` refuses NONE, and the name
    // `badge` is the trainings table, so only a set link is read, as `earned`.
    let mut linked = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(earned) AS earned
             FROM challenge
             WHERE earned != NONE",
        )
        .await
        .map_err(AppError::from)?;
    let links: Vec<Value> = linked.take(0).map_err(AppError::from)?;
    let mut badge_of = std::collections::BTreeMap::new();
    for row in links {
        let id = text_at(&row, "id");
        let badge = text_at(&row, "earned");
        if !id.is_empty() && !badge.is_empty() {
            badge_of.insert(id, badge);
        }
    }
    let mut scored = 0_i64;
    for challenge in challenges {
        let starts = text_at(&challenge, "starts");
        let ends = text_at(&challenge, "ends");
        if today < starts || today > ends {
            continue;
        }
        let Some(goal) = goal_of(ctx, &text_at(&challenge, "goal")).await? else {
            continue;
        };
        let challenge_id = text_at(&challenge, "id");
        let members = members(ctx, &challenge_id).await?;
        let badge = badge_of
            .get(&challenge_id)
            .map(String::as_str)
            .unwrap_or("");
        let badge_name = if badge.is_empty() {
            None
        } else {
            badge_name(ctx, badge).await?
        };
        for person in members {
            if !may_read(ctx, &person, &goal.model).await? {
                continue;
            }
            let value = measure(ctx, &goal, &person, &starts, &ends).await?;
            write_score(ctx, &challenge_id, &person, value).await?;
            if let Some(name) = badge_name.as_deref()
                && value >= goal.target
            {
                write_badge(ctx, badge, name, &person, &challenge_id).await?;
            }
            scored += 1;
        }
    }
    if scored == 0 {
        return Ok(unchanged(json!({ "scored": 0 })));
    }
    Ok(json!({ "scored": scored }))
}

async fn goal_of(ctx: &Ctx, id: &str) -> Result<Option<GoalRow>> {
    if id.is_empty() {
        return Ok(None);
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT model, measure, sum_field, who_field, who_record, on_field,
                    filter_field, filter_equals, target
             FROM type::record('goal', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    if text_at(&row, "model").is_empty() {
        return Ok(None);
    }
    Ok(Some(GoalRow {
        model: text_at(&row, "model"),
        measure: text_at(&row, "measure"),
        sum_field: some_text(&row, "sum_field"),
        who_field: text_at(&row, "who_field"),
        who_record: row
            .get("who_record")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        on_field: some_text(&row, "on_field"),
        filter_field: some_text(&row, "filter_field"),
        filter_equals: some_text(&row, "filter_equals"),
        target: whole(row.get("target")),
    }))
}

async fn members(ctx: &Ctx, challenge: &str) -> Result<Vec<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(person) AS person FROM challenge_member
             WHERE challenge = type::record('challenge', $id)",
        )
        .bind(("id", challenge.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .iter()
        .map(|row| text_at(row, "person"))
        .filter(|person| !person.is_empty())
        .collect())
}

async fn badge_name(ctx: &Ctx, id: &str) -> Result<Option<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT name FROM type::record('goal_badge', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .next()
        .and_then(|row| some_text(&row, "name")))
}

async fn may_read(ctx: &Ctx, person: &str, model: &str) -> Result<bool> {
    let user = match identity::get_by_id(ctx.handle(), person).await {
        Ok(user) => user,
        Err(_) => return Ok(false),
    };
    if user.state().ok().is_none_or(|state| !state.may_sign_in()) {
        return Ok(false);
    }
    let Ok(role) = user.role() else {
        return Ok(false);
    };
    let principal = Principal {
        user: user.id.clone(),
        email: user.email.clone(),
        role,
        session: None,
        kind: "account".into(),
        portal: None,
        guest: None,
        lendings: Vec::new(),
        connector: None,
        modules: user.modules.clone(),
        added: user.added.clone(),
        delegation: user.delegation.clone(),
        view_only: false,
        script_grants: None,
    };
    Ok(permission::allows_for(&principal, &read_of(model)))
}

fn read_of(model: &str) -> String {
    match model {
        "activity" => "activities.read".to_string(),
        "app_user" | "session" => "identity.read".to_string(),
        "screen_open" => permission::SHELL.to_string(),
        "mail" => "mail.read".to_string(),
        other => format!("{other}.read"),
    }
}

async fn measure(ctx: &Ctx, goal: &GoalRow, person: &str, starts: &str, ends: &str) -> Result<i64> {
    let who_cmp = who_cmp(&goal.who_field, goal.who_record)?;
    let window = window_sql(goal.on_field.as_deref())?;
    let narrow = narrow_sql(goal.filter_field.as_deref())?;
    let equals = goal.filter_equals.clone().unwrap_or_default();
    let measured = if goal.measure == "sum" {
        // A decimal comes back as text (`7.20` stored is `7.2`). An integer
        // stays a whole number, so a count stored as one is not in cents.
        format!(
            "<string> {}",
            word(goal.sum_field.as_deref().unwrap_or(""), "sumField")?
        )
    } else {
        "id".to_string()
    };
    // The night job is the machine. A tagged model is this person's
    // companies, read on their session: the editor connection would add
    // every company's rows (spec 189).
    let tagged = crate::company::TAGGED.contains(&goal.model.as_str());
    let handle = if tagged {
        match ctx.as_scheduled_by(person).await {
            Ok(as_them) => as_them.handle().company_read(),
            Err(_) => ctx.handle().company_read(),
        }
    } else {
        ctx.handle().clone()
    };
    let company = if tagged { crate::company::READ_AND } else { "" };
    let mut request = handle
        .conn()
        .query(format!(
            "SELECT {measured} AS n FROM type::table($table) WHERE {who_cmp} {window} {narrow}{company}"
        ))
        .bind(("table", goal.model.clone()))
        .bind(("person", person.to_string()))
        .bind(("starts", starts.to_string()))
        .bind(("ends", ends.to_string()))
        .bind(("equals", equals));
    if tagged {
        let (open, companies) = crate::company::bound(&handle);
        request = request
            .bind(("xl_open", open))
            .bind(("xl_companies", companies));
    }
    let mut response = request.await.map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    // A goal nobody has a row for yet is zero. That is a score, not an error.
    if rows.is_empty() {
        return Ok(0);
    }
    if goal.measure == "sum" {
        let mut total = 0_i64;
        for row in rows {
            total = total.saturating_add(whole(row.get("n")));
        }
        Ok(total)
    } else {
        Ok(i64::try_from(rows.len()).unwrap_or(i64::MAX))
    }
}

async fn write_score(ctx: &Ctx, challenge: &str, person: &str, value: i64) -> Result<()> {
    let id = row_id(challenge, person);
    ctx.handle()
        .conn()
        .query(
            "UPSERT type::record('score', $id) SET
                 challenge = type::record('challenge', $challenge),
                 person = type::record('app_user', $person),
                 value = $value",
        )
        .bind(("id", id))
        .bind(("challenge", challenge.to_string()))
        .bind(("person", person.to_string()))
        .bind(("value", value))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

async fn write_badge(
    ctx: &Ctx,
    badge: &str,
    name: &str,
    person: &str,
    challenge: &str,
) -> Result<()> {
    let id = row_id(&format!("{badge}:{person}"), challenge);
    ctx.handle()
        .conn()
        .query(
            "UPSERT type::record('goal_award', $id) SET
                 earned = type::record('goal_badge', $badge), name = $name,
                 person = type::record('app_user', $person),
                 challenge = type::record('challenge', $challenge),
                 at = $at",
        )
        .bind(("id", id))
        .bind(("badge", badge.to_string()))
        .bind(("name", name.to_string()))
        .bind(("person", person.to_string()))
        .bind(("challenge", challenge.to_string()))
        .bind(("at", ctx.now()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

fn who_cmp(field: &str, record: bool) -> Result<String> {
    let field = word(field, "whoField")?;
    if record {
        Ok(format!("{field} = type::record('app_user', $person)"))
    } else {
        Ok(format!("{field} = $person"))
    }
}

fn window_sql(field: Option<&str>) -> Result<String> {
    match field {
        Some(field) => {
            let field = word(field, "onField")?;
            Ok(format!("AND {field} >= $starts AND {field} <= $ends"))
        }
        None => Ok(String::new()),
    }
}

fn narrow_sql(field: Option<&str>) -> Result<String> {
    match field {
        Some(field) => {
            let field = word(field, "filterField")?;
            Ok(format!("AND {field} = $equals"))
        }
        None => Ok(String::new()),
    }
}

fn row_id(left: &str, right: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(left.as_bytes());
    hasher.update([0]);
    hasher.update(right.as_bytes());
    hex::encode(hasher.finalize())
}

fn measure_of(raw: &str) -> Result<&'static str> {
    match raw.trim() {
        "count" => Ok("count"),
        "sum" => Ok("sum"),
        _ => Err(AppError::new("gamification.bad_measure").on_field("measure")),
    }
}

fn tidy_name(raw: &str, field: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::new("gamification.bad_name").on_field(field));
    }
    Ok(name.to_string())
}

fn word(raw: &str, field: &str) -> Result<String> {
    let name = raw.trim();
    let ok = (1..=41).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        return Err(AppError::new("gamification.needs_field").on_field(field));
    }
    Ok(name.to_string())
}

fn optional_word(raw: Option<String>, field: &str) -> Result<Option<String>> {
    match crate::wire::tidy(raw) {
        Some(text) => word(&text, field).map(Some),
        None => Ok(None),
    }
}

fn optional_text(raw: Option<String>, field: &str) -> Result<Option<String>> {
    match crate::wire::tidy(raw) {
        Some(text) if text.chars().count() <= 500 => Ok(Some(text)),
        Some(_) => Err(AppError::new("gamification.bad_name").on_field(field)),
        None => Ok(None),
    }
}

fn a_day(raw: &str, field: &str) -> Result<String> {
    let text = raw.trim();
    if NaiveDate::parse_from_str(text, "%Y-%m-%d").is_err() {
        return Err(AppError::new("gamification.bad_period").on_field(field));
    }
    Ok(text.to_string())
}

fn members_of(raw: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for member in raw {
        let id = member.trim();
        if id.is_empty() || out.iter().any(|have: &String| have == id) {
            continue;
        }
        out.push(id.to_string());
    }
    if out.is_empty() {
        return Err(AppError::new("gamification.not_a_member").on_field("members"));
    }
    Ok(out)
}

fn text_at(value: &Value, field: &str) -> String {
    match value.get(field) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.as_str().unwrap_or("").to_string(),
        None => String::new(),
    }
}

fn some_text(value: &Value, field: &str) -> Option<String> {
    let text = text_at(value, field);
    if text.is_empty() { None } else { Some(text) }
}

fn whole(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
        // An integer string stays that integer. A decimal string is money,
        // half-up to two places, in whole cents: a goal's target is typed in
        // hundredths in every currency. A float is not money.
        Some(Value::String(text)) => text.parse().unwrap_or_else(|_| {
            crate::arrange::kurus_of(&Value::String(text.clone()), 2).unwrap_or(0)
        }),
        _ => 0,
    }
}
