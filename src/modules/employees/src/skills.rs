//! Skills and résumés (spec 178): the workspace's skill types, its skills
//! with a level, what each position asks for, what a person has, the lines of
//! their résumé, and the report that compares the two.

use std::collections::{BTreeMap, HashMap};

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{
    EmployeeSkill, NewEmployeeSkill, NewPositionSkill, NewResumeLine, NewSkill, NewSkillType,
    PositionSkill, ResumeLine, Skill, SkillCard, SkillChange, SkillGap, SkillType,
};

const TYPE_FIELDS: &str = "record::id(id) AS id, code, name, note, archived, version";
const SKILL_FIELDS: &str = "record::id(id) AS id, code, name, \
     IF type = NONE THEN NONE ELSE type.code END AS type_code, type.name AS type_name, \
     level, note, archived, version";
const POSITION_SKILL_FIELDS: &str = "record::id(id) AS id, \
     position.code AS position_code, position.name AS position_name, \
     record::id(position) AS position_id, skill.code AS skill_code, \
     skill.name AS skill_name, record::id(skill) AS skill_id, required_level, version";
const EMPLOYEE_SKILL_FIELDS: &str = "record::id(id) AS id, \
     record::id(employee) AS employee_id, skill.code AS skill_code, \
     skill.name AS skill_name, skill.type.name AS type_name, \
     record::id(skill) AS skill_id, level, years, note, assessed_on, version";
const RESUME_FIELDS: &str = "record::id(id) AS id, record::id(employee) AS employee_id, \
     kind, title, organization, from_day, to_day, detail, source, created_at, version";

fn a_level(level: i64) -> Result<i64> {
    if (1..=5).contains(&level) {
        Ok(level)
    } else {
        Err(AppError::new("employees.bad_skill_level").on_field("level"))
    }
}

fn a_day(text: Option<String>, field: &str) -> Result<Option<String>> {
    match tidy(text) {
        Some(text) => chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
            .map(|day| Some(day.format("%Y-%m-%d").to_string()))
            .map_err(|_| AppError::new("employees.not_a_day").on_field(field)),
        None => Ok(None),
    }
}

fn a_kind(kind: &str) -> Result<String> {
    let kind = kind.trim().to_ascii_lowercase();
    if [
        "experience",
        "education",
        "training",
        "certificate",
        "skill",
    ]
    .contains(&kind.as_str())
    {
        Ok(kind)
    } else {
        Err(AppError::new("employees.bad_resume_kind").on_field("kind"))
    }
}

/// A card's id, given the card's id or `employees:<id>`.
async fn a_card(handle: &Handle, named: &str) -> Result<String> {
    let id = named.trim().trim_start_matches("employees:").to_string();
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('employees', $id)")
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?;
    let row: Option<String> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("employees.not_found").with("id", named))
}

async fn a_type(handle: &Handle, code: &str) -> Result<String> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM skill_type
             WHERE code = string::uppercase(string::trim($code)) LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<String> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| {
        AppError::new("employees.no_such_skill_type")
            .with("code", code)
            .on_field("type")
    })
}

async fn a_skill(handle: &Handle, code: &str) -> Result<String> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM skill
             WHERE code = string::uppercase(string::trim($code)) LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<String> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| {
        AppError::new("employees.no_such_skill")
            .with("code", code)
            .on_field("skill")
    })
}

async fn a_position(handle: &Handle, code: &str) -> Result<String> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM positions
             WHERE code = string::uppercase(string::trim($code)) LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<String> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| {
        AppError::new("employees.no_such_position")
            .with("code", code)
            .on_field("position")
    })
}

// ─────────────────────────────── catalogue ───────────────────────────

pub async fn types(handle: &Handle, include_archived: bool) -> Result<Vec<SkillType>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TYPE_FIELDS} FROM skill_type
             WHERE $all = true OR archived = false ORDER BY code"
        ))
        .bind(("all", include_archived))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn save_type(ctx: &Ctx, input: NewSkillType) -> Result<SkillType> {
    let code = tidy(Some(input.code))
        .ok_or_else(|| AppError::new("employees.bad_skill_code").on_field("code"))?;
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("employees.bad_skill_name").on_field("name"))?;
    ensure_code(&code, "code")?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "UPSERT type::record('skill_type', $id) SET
                 code = string::uppercase(string::trim($code)), name = string::trim($name),
                 note = $note ?? note, archived = false,
                 version = (version ?? 0) + 1;",
        )
        .bind("id", &id)
        .bind("code", code)
        .bind("name", name)
        .bind("note", tidy(input.note))
        .run()
        .await?;
    one_type(ctx.handle(), &id).await
}

fn ensure_code(code: &str, field: &str) -> Result<()> {
    if code.chars().count() > 24 || code.trim().is_empty() {
        return Err(AppError::new("employees.bad_skill_code").on_field(field));
    }
    Ok(())
}

async fn one_type(handle: &Handle, id: &str) -> Result<SkillType> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TYPE_FIELDS} FROM type::record('skill_type', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<SkillType> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("employees.no_such_skill_type").with("id", id))
}

pub async fn skills(handle: &Handle, include_archived: bool) -> Result<Vec<Skill>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {SKILL_FIELDS} FROM skill
             WHERE $all = true OR archived = false ORDER BY name"
        ))
        .bind(("all", include_archived))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn save_skill(ctx: &Ctx, input: NewSkill) -> Result<Skill> {
    let code = tidy(Some(input.code))
        .ok_or_else(|| AppError::new("employees.bad_skill_code").on_field("code"))?;
    ensure_code(&code, "code")?;
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("employees.bad_skill_name").on_field("name"))?;
    let type_id = a_type(ctx.handle(), &input.type_code).await?;
    let level = a_level(input.level.unwrap_or(3))?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "UPSERT type::record('skill', $id) SET
                 code = string::uppercase(string::trim($code)), name = string::trim($name),
                 type = type::record('skill_type', $type_id), level = $level,
                 note = $note ?? note, archived = false,
                 version = (version ?? 0) + 1;",
        )
        .bind("id", &id)
        .bind("code", code)
        .bind("name", name)
        .bind("type_id", type_id)
        .bind("level", level)
        .bind("note", tidy(input.note))
        .run()
        .await?;
    one_skill(ctx.handle(), &id).await
}

pub async fn update_skill(ctx: &Ctx, input: SkillChange) -> Result<Skill> {
    let before = one_skill(ctx.handle(), &input.id).await?;
    if before.version != input.version {
        return Err(AppError::new("employees.stale")
            .with("id", input.id)
            .on_field("version"));
    }
    let level = match input.level {
        Some(level) => Some(a_level(level)?),
        None => None,
    };
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('skill', $id) SET
                 name = $name ?? name, level = $level ?? level,
                 note = $note ?? note, archived = $archived ?? archived,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"employees.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("id", input.id.clone())
        .bind("version", input.version)
        .bind("name", tidy(input.name))
        .bind("level", level)
        .bind("note", input.note)
        .bind("archived", input.archived)
        .run()
        .await?;
    one_skill(ctx.handle(), &input.id).await
}

async fn one_skill(handle: &Handle, id: &str) -> Result<Skill> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {SKILL_FIELDS} FROM type::record('skill', $id)"
        ))
        .bind(("id", id.trim().trim_start_matches("skill:").to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Skill> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("employees.no_such_skill").with("id", id))
}

// ─────────────────────────── what a position asks ────────────────────

pub async fn position_skills(
    handle: &Handle,
    position: Option<String>,
) -> Result<Vec<PositionSkill>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {POSITION_SKILL_FIELDS} FROM position_skill
             WHERE ($position = NONE OR position = type::record('positions', $position))
             ORDER BY position_code, skill_name"
        ))
        .bind(("position", tidy(position)))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn set_position_skill(ctx: &Ctx, input: NewPositionSkill) -> Result<PositionSkill> {
    let position = a_position(ctx.handle(), &input.position).await?;
    let skill = a_skill(ctx.handle(), &input.skill).await?;
    let required = a_level(input.required_level)?;
    ctx.handle()
        .guarded(
            "UPSERT type::record('position_skill', string::concat($position, '-', $skill)) SET
                 position = type::record('positions', $position),
                 skill = type::record('skill', $skill), required_level = $required,
                 version = (version ?? 0) + 1;",
        )
        .bind("position", &position)
        .bind("skill", &skill)
        .bind("required", required)
        .run()
        .await?;
    let rows = position_skills(ctx.handle(), Some(position)).await?;
    rows.into_iter()
        .find(|row| row.skill_code == input.skill.trim().to_uppercase())
        .ok_or_else(|| AppError::internal("employees.not_created"))
}

pub async fn remove_position_skill(ctx: &Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .conn()
        .query("DELETE type::record('position_skill', $id) RETURN BEFORE;")
        .bind((
            "id",
            id.trim().trim_start_matches("position_skill:").to_string(),
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

// ───────────────────────────── one person ────────────────────────────

pub async fn employee_skills(handle: &Handle, employee: &str) -> Result<Vec<EmployeeSkill>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {EMPLOYEE_SKILL_FIELDS} FROM employee_skill
             WHERE employee = type::record('employees', $employee)
             ORDER BY skill_name"
        ))
        .bind((
            "employee",
            employee.trim().trim_start_matches("employees:").to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn set_skill(ctx: &Ctx, input: NewEmployeeSkill) -> Result<EmployeeSkill> {
    let employee = match tidy(input.employee).or_else(|| tidy(input.id)) {
        Some(named) => a_card(ctx.handle(), &named).await?,
        None => return Err(AppError::new("employees.say_the_employee").on_field("employee")),
    };
    let named = tidy(input.skill).or_else(|| tidy(input.skill_code));
    let skill = match named {
        Some(code) => a_skill(ctx.handle(), &code).await?,
        None => return Err(AppError::new("employees.bad_skill_code").on_field("skill")),
    };
    let level = a_level(input.level)?;
    let years: Option<Decimal> = match input.years {
        Some(years) if years >= Decimal::ZERO && years <= Decimal::from(80) => Some(years),
        Some(_) => {
            return Err(AppError::new("employees.bad_skill_years").on_field("years"));
        }
        None => None,
    };
    let assessed = a_day(input.assessed_on, "assessedOn")?;
    ctx.handle()
        .guarded(
            "UPSERT type::record('employee_skill', string::concat($employee, '-', $skill)) SET
                 employee = type::record('employees', $employee),
                 skill = type::record('skill', $skill), level = $level,
                 years = IF ($years ?? NONE) = NONE THEN NONE ELSE <decimal> $years END,
                 note = $note ?? NONE, assessed_on = $assessed ?? NONE,
                 version = (version ?? 0) + 1;",
        )
        .bind("employee", &employee)
        .bind("skill", &skill)
        .bind("level", level)
        .bind("years", years.map(|years| years.to_string()))
        .bind("note", tidy(input.note))
        .bind("assessed", assessed)
        .run()
        .await?;
    let rows = employee_skills(ctx.handle(), &employee).await?;
    rows.into_iter()
        .find(|row| row.skill_id == skill)
        .ok_or_else(|| AppError::internal("employees.not_created"))
}

pub async fn remove_skill(ctx: &Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .conn()
        .query("DELETE type::record('employee_skill', $id) RETURN BEFORE;")
        .bind((
            "id",
            id.trim().trim_start_matches("employee_skill:").to_string(),
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

// ─────────────────────────────── résumé ──────────────────────────────

pub async fn resume(handle: &Handle, employee: &str) -> Result<Vec<ResumeLine>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RESUME_FIELDS} FROM employee_resume
             WHERE employee = type::record('employees', $employee)
             ORDER BY from_day DESC, created_at DESC"
        ))
        .bind((
            "employee",
            employee.trim().trim_start_matches("employees:").to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn add_resume(ctx: &Ctx, input: NewResumeLine) -> Result<ResumeLine> {
    let employee = match tidy(input.employee).or_else(|| tidy(input.id)) {
        Some(named) => a_card(ctx.handle(), &named).await?,
        None => return Err(AppError::new("employees.say_the_employee").on_field("employee")),
    };
    let kind = a_kind(&input.kind)?;
    let title = tidy(Some(input.title))
        .ok_or_else(|| AppError::new("employees.bad_resume_title").on_field("title"))?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('employee_resume', $id) SET
                 employee = type::record('employees', $employee), kind = $kind,
                 title = $title, organization = $organization ?? NONE,
                 from_day = $from_day ?? NONE, to_day = $to_day ?? NONE,
                 detail = $detail ?? NONE, source = NONE,
                 created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("employee", &employee)
        .bind("kind", kind)
        .bind("title", title)
        .bind("organization", tidy(input.organization))
        .bind("from_day", a_day(input.from_day, "fromDay")?)
        .bind("to_day", a_day(input.to_day, "toDay")?)
        .bind("detail", tidy(input.detail))
        .bind("me", ctx.actor())
        .run()
        .await?;
    one_resume(ctx.handle(), &id).await
}

pub async fn remove_resume(ctx: &Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .conn()
        .query("DELETE type::record('employee_resume', $id) RETURN BEFORE;")
        .bind((
            "id",
            id.trim().trim_start_matches("employee_resume:").to_string(),
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn one_resume(handle: &Handle, id: &str) -> Result<ResumeLine> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RESUME_FIELDS} FROM type::record('employee_resume', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<ResumeLine> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("employees.no_such_resume").with("id", id))
}

/// One card with its skills and its résumé, for its own screen.
pub async fn card(ctx: &Ctx, id: &str) -> Result<SkillCard> {
    let employee = crate::actions::get(ctx.handle(), id).await?;
    Ok(SkillCard {
        skills: employee_skills(ctx.handle(), &employee.id).await?,
        resume: resume(ctx.handle(), &employee.id).await?,
        employee,
    })
}

/// A training a person finished, written on their résumé once (spec 178).
///
/// Called by the trainings module through `published`; a second call with the
/// same source writes nothing.
pub async fn record_training(
    handle: &Handle,
    employee: &str,
    title: &str,
    day: &str,
    source: &str,
) -> Result<()> {
    let employee = employee.trim().trim_start_matches("employees:").to_string();
    let id = ids::new_id();
    handle
        .guarded(
            "LET $there = (SELECT VALUE id FROM employee_resume
                 WHERE employee = type::record('employees', $employee)
                   AND source = $source ORDER BY id LIMIT 1);
             IF array::len($there) = 0 {
                 CREATE type::record('employee_resume', $id) SET
                     employee = type::record('employees', $employee), kind = 'training',
                     title = $title, from_day = $day, source = $source,
                     created_by = type::record('app_user', 'system');
             };",
        )
        .bind("id", &id)
        .bind("employee", &employee)
        .bind("title", title.to_string())
        .bind("day", day.to_string())
        .bind("source", source.to_string())
        .run()
        .await?;
    Ok(())
}

// ─────────────────────────────── the gap ─────────────────────────────

#[derive(Debug, Clone, SurrealValue)]
struct PersonRow {
    id: String,
    position: String,
}

#[derive(Debug, Clone, SurrealValue)]
struct LevelRow {
    employee: String,
    skill: String,
    level: i64,
}

/// Every position's requirements against the people in it: how many are at
/// or above the level, and how many are below it or have no row.
pub async fn gap(handle: &Handle) -> Result<Vec<SkillGap>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {POSITION_SKILL_FIELDS} FROM position_skill
             WHERE position.archived = false ORDER BY position_code, skill_name;
             SELECT record::id(id) AS id, record::id(position) AS position FROM employees
             WHERE archived = false AND position != NONE;
             SELECT record::id(employee) AS employee, record::id(skill) AS skill, level
             FROM employee_skill;"
        ))
        .await
        .map_err(AppError::from)?;
    let requirements: Vec<PositionSkill> = found.take(0).map_err(AppError::from)?;
    let people: Vec<PersonRow> = found.take(1).map_err(AppError::from)?;
    let levels: Vec<LevelRow> = found.take(2).map_err(AppError::from)?;

    let mut by_position: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for person in people {
        by_position
            .entry(person.position)
            .or_default()
            .push(person.id);
    }
    let mut level_of: HashMap<(String, String), i64> = HashMap::new();
    for row in levels {
        level_of.insert((row.employee, row.skill), row.level);
    }

    let mut out = Vec::new();
    for requirement in requirements {
        let roster = by_position
            .get(&requirement.position_id)
            .cloned()
            .unwrap_or_default();
        let covered = roster
            .iter()
            .filter(|person| {
                level_of
                    .get(&((*person).clone(), requirement.skill_id.clone()))
                    .is_some_and(|level| *level >= requirement.required_level)
            })
            .count();
        let people = i64::try_from(roster.len()).unwrap_or(i64::MAX);
        let covered = i64::try_from(covered).unwrap_or(0);
        out.push(SkillGap {
            position: requirement.position_id,
            position_code: requirement.position_code,
            position_name: requirement.position_name,
            skill: requirement.skill_id,
            skill_code: requirement.skill_code,
            skill_name: requirement.skill_name,
            required_level: requirement.required_level,
            people,
            covered,
            gaps: people - covered,
        });
    }
    Ok(out)
}
