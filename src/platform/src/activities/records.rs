use serde_json::Value;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Role;

use super::shared::{a_day, text_at};
use super::types::{Activity, Keep, READ, activity_from, stored_type};

/// Activities on one record. An unknown field is ignored: a screen also
/// sends the period and a page size. Nothing on the record is an empty list,
/// including a record that does not exist, so opening the screen never fails
/// for want of an activity. Staff see only the rows assigned to them: the
/// note on somebody else's row stays with that person. A company-tagged
/// record the caller is not in answers nothing, the same wall as the record
/// itself (spec 189). Tagging the activity row is a separate decision.
pub async fn of(ctx: &Ctx, input: &Value) -> Result<Vec<Activity>> {
    let table = input
        .get("table")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let id = input.get("id").and_then(Value::as_str).unwrap_or("").trim();
    if table.is_empty() || id.is_empty() {
        return Ok(Vec::new());
    }
    if parent_hidden(ctx, table, id).await? {
        return Ok(Vec::new());
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {READ} FROM activity
             WHERE record_table = $table AND record_id = $id
             ORDER BY done, due_on
             LIMIT 200"
        ))
        .bind(("table", table.to_string()))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let staff = ctx.principal().role == Role::Staff;
    let user = ctx.principal().user.as_str();
    Ok(rows
        .iter()
        .filter(|row| {
            row.get("id").and_then(Value::as_str).is_some() || !text_at(row, "summary").is_empty()
        })
        .map(|row| activity_from(ctx, row))
        .filter(|activity| !staff || activity.assignee == user)
        .collect())
}

/// Whether this record is a company document the caller may not read.
/// A record that is not there is not hidden: an activity may name one that
/// does not exist yet. A table this database has no company column for is
/// not hidden either.
async fn parent_hidden(ctx: &Ctx, table: &str, id: &str) -> Result<bool> {
    if ctx.sees_every_company() || !crate::company::TAGGED.contains(&table) {
        return Ok(false);
    }
    let mut response = match ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
             FROM ONLY type::record($table, $id)",
        )
        .bind(("table", table.to_string()))
        .bind(("id", id.to_string()))
        .await
    {
        Ok(response) => response,
        // No such table in this workspace: there is no company to refuse.
        Err(err) if missing_table(&err.to_string()) => return Ok(false),
        Err(err) => return Err(AppError::from(err)),
    };
    let company: Option<String> = match response.take(0) {
        Ok(company) => company,
        Err(err) if missing_table(&err.to_string()) => return Ok(false),
        Err(err) => return Err(AppError::from(err)),
    };
    let Some(company) = company.filter(|company| !company.is_empty()) else {
        return Ok(false);
    };
    Ok(!ctx.companies().contains(&company))
}

pub(crate) fn missing_table(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("does not exist")
        || text.contains("doesn't exist")
        || (text.contains("table") && text.contains("not found"))
}

/// Copy one row onto the platform activity. `Ok(false)` leaves it where it
/// was: there is no such type, or nobody in this workspace to assign it to.
/// The person who happened to open the screen is not that assignee.
/// A second copy of the same id writes again only when something changed.
pub async fn keep(ctx: &Ctx, row: Keep) -> Result<bool> {
    let id = match record_id_of(&row.id) {
        Ok(id) => id,
        Err(_) => return Ok(false),
    };
    let table = match kind_of(&row.record_table) {
        Ok(table) => table,
        Err(_) => return Ok(false),
    };
    let record = match record_id_of(&row.record_id) {
        Ok(record) => record,
        Err(_) => return Ok(false),
    };
    let assignee = match record_id_of(&row.assignee) {
        Ok(assignee) => assignee,
        Err(_) => return Ok(false),
    };
    if !person_exists(ctx.handle(), &assignee).await? {
        return Ok(false);
    }
    let kind = match stored_type(ctx.handle(), &row.type_code).await {
        Ok(kind) => kind,
        Err(err) if err.code == "activities.not_a_type" => return Ok(false),
        Err(err) => return Err(err),
    };
    let due = match a_day(&row.due_on) {
        Ok(due) => due,
        Err(_) => return Ok(false),
    };
    let full = row.summary.trim();
    if full.is_empty() {
        return Ok(false);
    }
    let summary: String = full.chars().take(200).collect();
    let note = match crate::wire::tidy(row.note) {
        Some(text) => Some(text.chars().take(4000).collect()),
        None if full.chars().count() > 200 => Some(full.chars().take(4000).collect()),
        None => None,
    };
    if let Some(current) = found(ctx, &id).await?
        && current.summary == summary
        && current.note == note
        && current.due_on == due
        && current.assignee == assignee
        && current.record_table.as_deref() == Some(table.as_str())
        && current.record_id.as_deref() == Some(record.as_str())
        && current.type_code == kind.id
        && current.done == row.done
    {
        return Ok(true);
    }
    if found(ctx, &id).await?.is_some() {
        ctx.handle()
            .conn()
            .query(
                "UPDATE type::record('activity', $id) SET
                     record_table = $table, record_id = $record,
                     type = type::record('activity_type', $type),
                     summary = $summary, note = $note, due_on = $due,
                     assignee = type::record('app_user', $assignee),
                     done = $done,
                     done_at = IF $done THEN (done_at ?? time::now()) ELSE NONE END,
                     version = version + 1",
            )
            .bind(("id", id))
            .bind(("table", table))
            .bind(("record", record))
            .bind(("type", kind.id.clone()))
            .bind(("summary", summary))
            .bind(("note", note))
            .bind(("due", due))
            .bind(("assignee", assignee))
            .bind(("done", row.done))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    } else {
        ctx.handle()
            .conn()
            .query(
                "CREATE type::record('activity', $id) SET
                     record_table = $table, record_id = $record,
                     type = type::record('activity_type', $type),
                     summary = $summary, note = $note, due_on = $due,
                     assignee = type::record('app_user', $assignee),
                     done = $done,
                     done_at = IF $done THEN time::now() ELSE NONE END,
                     version = 1",
            )
            .bind(("id", id))
            .bind(("table", table))
            .bind(("record", record))
            .bind(("type", kind.id))
            .bind(("summary", summary))
            .bind(("note", note))
            .bind(("due", due))
            .bind(("assignee", assignee))
            .bind(("done", row.done))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    }
    Ok(true)
}
pub(crate) async fn found(ctx: &Ctx, id: &str) -> Result<Option<Activity>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!("SELECT {READ} FROM type::record('activity', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    if row.get("id").and_then(Value::as_str).is_none() && text_at(&row, "summary").is_empty() {
        return Ok(None);
    }
    Ok(Some(activity_from(ctx, &row)))
}
pub(super) async fn assignee_of(
    ctx: &Ctx,
    sent: Option<String>,
    default_assignee: Option<String>,
) -> Result<String> {
    let chosen = crate::wire::tidy(sent).or(default_assignee);
    let id = match chosen {
        Some(id) => id,
        None if person_exists(ctx.handle(), &ctx.principal().user).await? => {
            ctx.principal().user.clone()
        }
        None => return Err(AppError::new("activities.assignee_needed").on_field("assignee")),
    };
    if !person_exists(ctx.handle(), &id).await? {
        return Err(AppError::new("activities.no_such_person").on_field("assignee"));
    }
    Ok(id)
}

pub(super) async fn person_exists(handle: &Handle, id: &str) -> Result<bool> {
    if id.is_empty() || id == "system" {
        return Ok(false);
    }
    let mut response = handle
        .conn()
        .query("RETURN record::exists(type::record('app_user', $id))")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let exists: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(exists == Some(true))
}

pub(super) fn record_of(
    table: Option<String>,
    id: Option<String>,
) -> Result<(Option<String>, Option<String>)> {
    let table = crate::wire::tidy(table);
    let id = crate::wire::tidy(id);
    match (table, id) {
        (None, None) => Ok((None, None)),
        (Some(table), Some(id)) => Ok((Some(kind_of(&table)?), Some(record_id_of(&id)?))),
        _ => Err(AppError::new("activities.record_half").on_field("record")),
    }
}

fn kind_of(raw: &str) -> Result<String> {
    let kind = raw.trim();
    let ok = (1..=61).contains(&kind.len())
        && kind
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase())
        && kind
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '.');
    if ok {
        Ok(kind.to_string())
    } else {
        Err(AppError::new("activities.not_a_record").on_field("recordTable"))
    }
}

fn record_id_of(raw: &str) -> Result<String> {
    let record = raw.trim();
    let ok = (1..=80).contains(&record.chars().count())
        && record.chars().all(|ch| {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == ':' || ch == '.'
        });
    if ok {
        Ok(record.to_string())
    } else {
        Err(AppError::new("activities.not_a_record").on_field("recordId"))
    }
}
