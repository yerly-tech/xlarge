//! Trainings, certificates and badges (spec 120): the catalogue; who
//! completed which training or holds which certificate, and when it expires,
//! banded due within 30 days and expired, and rung to the person and their
//! manager once a certificate and window; and the workspace's badges, awarded
//! to people once while the award stands.

use chrono::{Months, NaiveDate};
use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    At, Award, Awarding, Badge, Figures, NewBadge, NewRecord, NewTraining, OfCard, Record,
    RecordFilter, RecordRow, Training, TrainingChange,
};

const TRAINING_FIELDS: &str =
    "record::id(id) AS id, code, title, kind, hours, validity_months, archived, version";

const RECORD_FIELDS: &str = "record::id(id) AS id, record::id(employee) AS employee, \
     employee.name AS employee_name, \
     IF training = NONE THEN NONE ELSE record::id(training) END AS training, \
     IF training = NONE THEN NONE ELSE training.code END AS training_code, \
     IF training = NONE THEN title ELSE training.title END AS title, \
     completed_on, expires_on, file, \
     IF corrects = NONE THEN NONE ELSE record::id(corrects) END AS corrects, \
     IF replaced_by = NONE THEN NONE ELSE record::id(replaced_by) END AS replaced_by, \
     IF course_revision = NONE THEN NONE ELSE record::id(course_revision) END AS course_revision, \
     IF attempt = NONE THEN NONE ELSE record::id(attempt) END AS attempt, \
     created_at";

const BADGE_FIELDS: &str = "record::id(id) AS id, name, icon, archived, version";

const AWARD_FIELDS: &str = "record::id(id) AS id, record::id(badge) AS badge, \
     badge.name AS badge_name, badge.icon AS badge_icon, record::id(employee) AS employee, \
     employee.name AS employee_name, note, awarded_by.email AS awarded_by, awarded_at, \
     revoked_at";

const STALE: &str = "{\"code\":\"trainings.stale\",\"field\":\"version\"}";

/// Days before an expiry that a certificate is due.
pub const DUE_DAYS: i64 = 30;

const KINDS: [&str; 3] = ["internal", "external", "statutory"];

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "trainings.admin")
}

fn day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("trainings.not_a_day").on_field(field))
}

/// Where a certificate stands on a day.
pub fn standing(expires_on: Option<&str>, today: NaiveDate) -> &'static str {
    let Some(expires) = expires_on.and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
    else {
        return "lasting";
    };
    if expires < today {
        "expired"
    } else if expires - today <= chrono::Duration::days(DUE_DAYS) {
        "due"
    } else {
        "valid"
    }
}

fn shown(row: RecordRow, today: NaiveDate) -> Record {
    Record {
        standing: standing(row.expires_on.as_deref(), today).to_string(),
        row,
    }
}

async fn staff_card(handle: &Handle, card: &str) -> Result<String> {
    let card = card.trim().trim_start_matches("employees:");
    xlarge_module_employees::published::card(handle, card)
        .await?
        .map(|staff| staff.id)
        .ok_or_else(|| AppError::not_found("trainings.no_such_card").on_field("employee"))
}

// ───────────────────────────── catalogue ─────────────────────────────

pub async fn trainings(handle: &Handle) -> Result<Vec<Training>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TRAINING_FIELDS} FROM training ORDER BY archived, code"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// A training by its id or its code.
pub async fn training(handle: &Handle, named: &str) -> Result<Training> {
    let named = named.trim();
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TRAINING_FIELDS} FROM training
                 WHERE id = type::record('training', $named) OR code = string::uppercase($named)
                 ORDER BY id LIMIT 1"
        ))
        .bind(("named", named.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Training> = found.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("trainings.no_such_training").on_field("training"))
}

fn checked_kind(kind: &str) -> Result<String> {
    let kind = kind.trim();
    if KINDS.contains(&kind) {
        Ok(kind.to_string())
    } else {
        Err(AppError::new("trainings.no_such_kind").on_field("kind"))
    }
}

fn checked_validity(months: Option<i64>) -> Result<Option<i64>> {
    match months {
        Some(months) if !(1..=600).contains(&months) => {
            Err(AppError::new("trainings.bad_validity").on_field("validityMonths"))
        }
        other => Ok(other),
    }
}

pub async fn create_training(ctx: &Ctx, input: NewTraining) -> Result<Vec<Training>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    let code = input.code.trim().to_uppercase();
    if code.is_empty() || code.chars().count() > 24 {
        return Err(AppError::new("trainings.say_the_code").on_field("code"));
    }
    let title = input.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::new("trainings.say_the_title").on_field("title"));
    }
    let hours = input.hours.unwrap_or_default();
    if hours < Decimal::ZERO {
        return Err(AppError::new("trainings.bad_hours").on_field("hours"));
    }
    let taken: Vec<String> = ctx
        .handle()
        .conn()
        .query("SELECT VALUE code FROM training WHERE code = $code")
        .bind(("code", code.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if !taken.is_empty() {
        return Err(AppError::conflict("trainings.code_taken").on_field("code"));
    }
    ctx.handle()
        .guarded(
            "CREATE training SET code = $code, title = $title, kind = $kind,
                 hours = <decimal> $hours, validity_months = $months ?? NONE;",
        )
        .bind("code", &code)
        .bind("title", title)
        .bind("kind", checked_kind(&input.kind)?)
        .bind("hours", hours.to_string())
        .bind("months", checked_validity(input.validity_months)?)
        .run()
        .await?;
    trainings(ctx.handle()).await
}

/// A training's title, kind, hours or validity, at the version read: what
/// was sent changes. A record already written keeps the expiry it was given.
pub async fn update_training(ctx: &Ctx, change: TrainingChange) -> Result<Vec<Training>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    let title = tidy(change.title);
    if title
        .as_deref()
        .is_some_and(|title| title.chars().count() > 200)
    {
        return Err(AppError::new("trainings.say_the_title").on_field("title"));
    }
    let kind = tidy(change.kind)
        .map(|kind| checked_kind(&kind))
        .transpose()?;
    if change.hours.is_some_and(|hours| hours < Decimal::ZERO) {
        return Err(AppError::new("trainings.bad_hours").on_field("hours"));
    }
    let version = match change.version {
        Some(version) => version,
        None => training(ctx.handle(), &change.id).await?.version,
    };
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('training', $id)
                 SET title = $title ?? title, kind = $kind ?? kind,
                     hours = IF ($hours ?? NONE) = NONE THEN hours ELSE <decimal> $hours END,
                     validity_months = $months ?? validity_months,
                     version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", change.id.trim())
        .bind("version", version)
        .bind("title", title)
        .bind("kind", kind)
        .bind("hours", change.hours.map(|hours| hours.to_string()))
        .bind("months", checked_validity(change.validity_months)?)
        .run()
        .await?;
    trainings(ctx.handle()).await
}

pub async fn archive_training(ctx: &Ctx, at: At, archived: bool) -> Result<Vec<Training>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('training', $id)
                 SET archived = $archived, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", at.id.trim())
        .bind("version", at.version)
        .bind("archived", archived)
        .run()
        .await?;
    trainings(ctx.handle()).await
}

// ────────────────────────────── records ──────────────────────────────

pub async fn record_row(handle: &Handle, id: &str) -> Result<RecordRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RECORD_FIELDS} FROM type::record('training_record', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<RecordRow> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("trainings.no_such_record").with("id", id))
}

/// A training completed, or a certification held: its expiry the day plus
/// the training's validity unless typed; correcting an earlier record of the
/// same person marks that one replaced, once, in the same write.
pub async fn add_record(ctx: &Ctx, input: NewRecord) -> Result<Record> {
    let handle = ctx.handle();
    let named = tidy(input.employee.clone())
        .or_else(|| tidy(input.id.clone()))
        .ok_or_else(|| AppError::new("trainings.say_who").on_field("employee"))?;
    let card = staff_card(handle, &named).await?;
    let completed = day(&input.completed_on, "completedOn")?;
    if completed > ctx.today().date {
        return Err(AppError::new("trainings.completed_later").on_field("completedOn"));
    }
    let (training, title) = match (tidy(input.training), tidy(input.title)) {
        (Some(named), None) => (Some(training(handle, &named).await?), None),
        (None, Some(title)) if title.chars().count() <= 200 => (None, Some(title)),
        _ => return Err(AppError::new("trainings.training_or_title").on_field("training")),
    };
    let expires = match tidy(input.expires_on) {
        Some(typed) => Some(day(&typed, "expiresOn")?),
        None => match training.as_ref().and_then(|one| one.validity_months) {
            Some(months) => Some(
                completed
                    .checked_add_months(Months::new(months as u32))
                    .ok_or_else(|| AppError::internal("trainings.bad_validity"))?,
            ),
            None => None,
        },
    };
    if expires.is_some_and(|expires| expires < completed) {
        return Err(AppError::new("trainings.expires_before").on_field("expiresOn"));
    }
    let corrects = match tidy(input.corrects) {
        Some(old) => {
            let old = record_row(handle, &old).await?;
            if old.employee != card {
                return Err(AppError::new("trainings.not_their_record").on_field("corrects"));
            }
            if old.replaced_by.is_some() {
                return Err(AppError::new("trainings.replaced_already").on_field("corrects"));
            }
            Some(old.id)
        }
        None => None,
    };
    let file = match tidy(input.file) {
        Some(file) => Some(xlarge_platform::files::get(handle, &file).await?.id),
        None => None,
    };
    let id = xlarge_platform::ids::new_id();
    // The person's own card says it too, after the record is kept.
    ctx.refuse_read_only("employees", "trainings.add_record")?;
    handle
        .guarded(
            "CREATE type::record('training_record', $id) SET
                 employee = type::record('employees', $card),
                 training = IF ($training ?? NONE) = NONE THEN NONE
                     ELSE type::record('training', $training) END,
                 title = $title ?? NONE, completed_on = $completed, expires_on = $expires ?? NONE,
                 file = $file ?? NONE,
                 corrects = IF ($corrects ?? NONE) = NONE THEN NONE
                     ELSE type::record('training_record', $corrects) END,
                 created_by = type::record('app_user', $me);
             IF ($corrects ?? NONE) != NONE {
                 LET $replaced = (UPDATE type::record('training_record', $corrects)
                     SET replaced_by = type::record('training_record', $id)
                     WHERE replaced_by = NONE RETURN VALUE id);
                 IF array::len($replaced) = 0 {
                     THROW '{\"code\":\"trainings.replaced_already\",\"field\":\"corrects\"}'
                 };
             };",
        )
        .bind("id", &id)
        .bind("card", &card)
        .bind("training", training.as_ref().map(|one| one.id.clone()))
        .bind("title", title)
        .bind("completed", completed.format("%Y-%m-%d").to_string())
        .bind(
            "expires",
            expires.map(|day| day.format("%Y-%m-%d").to_string()),
        )
        .bind("file", file.clone())
        .bind("corrects", corrects)
        .bind("me", ctx.actor())
        .run()
        .await?;
    if let Some(file) = file {
        xlarge_platform::files::set_about(handle, &file, Some(&format!("employees:{card}")))
            .await?;
    }
    let made = shown(record_row(handle, &id).await?, ctx.today().date);
    // A finished training lands on the person's résumé (spec 178), once:
    // the record's own id is the source, so a second pass writes no line.
    if let Err(err) = xlarge_module_employees::published::record_training(
        handle,
        &card,
        &made.row.title,
        &made.row.completed_on,
        &format!("training_record:{}", made.row.id),
    )
    .await
    {
        eprintln!("the training record did not reach the résumé: {err}");
    }
    Ok(made)
}

/// The records still standing, newest completed first (508), by where they
/// stand today, searched by person and title.
pub async fn records(ctx: &Ctx, filter: RecordFilter) -> Result<Listing<Record>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let today = ctx.today().date;
    let soon = today + chrono::Duration::days(DUE_DAYS);
    let mut conditions: Vec<&'static str> = vec!["replaced_by = NONE"];
    let mut binds = page.query_binds();
    binds.push((
        "today",
        serde_json::json!(today.format("%Y-%m-%d").to_string()),
    ));
    binds.push((
        "soon",
        serde_json::json!(soon.format("%Y-%m-%d").to_string()),
    ));
    match tidy(filter.standing).as_deref() {
        Some("expired") => conditions.push("expires_on != NONE AND expires_on < $today"),
        Some("due") => {
            conditions.push("expires_on != NONE AND expires_on >= $today AND expires_on <= $soon")
        }
        Some("valid") => conditions.push("(expires_on = NONE OR expires_on > $soon)"),
        _ => {}
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(employee.name) CONTAINS fn::fold_key($query)
              OR fn::fold_key(title ?? training.title) CONTAINS fn::fold_key($query))",
        );
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "training_record",
            fields: RECORD_FIELDS,
            order_by: "completed_on",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &RecordRow| Cursor::at(row.completed_on.clone(), row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|row| shown(row, today))
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

// ─────────────────────────────── badges ───────────────────────────────

pub async fn badges(handle: &Handle) -> Result<Vec<Badge>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {BADGE_FIELDS} FROM badge ORDER BY archived, name"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn add_badge(ctx: &Ctx, input: NewBadge) -> Result<Vec<Badge>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(AppError::new("trainings.say_the_badge").on_field("name"));
    }
    let icon = input.icon.trim();
    if !xlarge_catalog::icon::ALL.contains(&icon) {
        return Err(AppError::new("trainings.no_such_icon").on_field("icon"));
    }
    ctx.handle()
        .guarded("CREATE badge SET name = $name, icon = $icon;")
        .bind("name", name)
        .bind("icon", icon)
        .run()
        .await?;
    badges(ctx.handle()).await
}

pub async fn rename_badge(ctx: &Ctx, at: At, name: &str) -> Result<Vec<Badge>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(AppError::new("trainings.say_the_badge").on_field("name"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('badge', $id) SET name = $name, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", at.id.trim())
        .bind("version", at.version)
        .bind("name", name)
        .run()
        .await?;
    badges(ctx.handle()).await
}

pub async fn award(ctx: &Ctx, input: Awarding) -> Result<Award> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    let handle = ctx.handle();
    let named = tidy(input.employee.clone())
        .or_else(|| tidy(input.id.clone()))
        .ok_or_else(|| AppError::new("trainings.say_who").on_field("employee"))?;
    let card = staff_card(handle, &named).await?;
    let badge = badges(handle)
        .await?
        .into_iter()
        .find(|one| one.id == input.badge.trim())
        .ok_or_else(|| AppError::not_found("trainings.no_such_badge").on_field("badge"))?;
    if badge.archived {
        return Err(AppError::new("trainings.badge_archived").on_field("badge"));
    }
    let note = tidy(input.note);
    if note
        .as_deref()
        .is_some_and(|note| note.chars().count() > 500)
    {
        return Err(AppError::new("trainings.note_too_long").on_field("note"));
    }
    let id = xlarge_platform::ids::new_id();
    let made = handle
        .guarded(
            "CREATE type::record('badge_award', $id) SET badge = type::record('badge', $badge),
                 employee = type::record('employees', $card), note = $note ?? NONE,
                 held = string::concat($badge, ':', $card),
                 awarded_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("badge", &badge.id)
        .bind("card", &card)
        .bind("note", note)
        .bind("me", ctx.actor())
        .run()
        .await;
    if let Err(err) = made {
        if err.code == "db.conflict" || err.code.ends_with("already_exists") || err.status == 409 {
            return Err(AppError::conflict("trainings.held_already").on_field("badge"));
        }
        return Err(err);
    }
    award_row(handle, &id).await
}

pub async fn award_row(handle: &Handle, id: &str) -> Result<Award> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {AWARD_FIELDS} FROM type::record('badge_award', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Award> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("trainings.no_such_award").with("id", id))
}

/// An award revoked, kept with who and when; revoking one already revoked
/// changes nothing and is no fault (506).
pub async fn revoke(ctx: &Ctx, id: &str) -> Result<Award> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    let handle = ctx.handle();
    let award = award_row(handle, id).await?;
    if award.revoked_at.is_some() {
        return Ok(award);
    }
    handle
        .guarded(
            "UPDATE type::record('badge_award', $id)
                 SET revoked_by = type::record('app_user', $me), revoked_at = time::now(),
                     held = NONE
                 WHERE revoked_at = NONE;",
        )
        .bind("id", &award.id)
        .bind("me", ctx.actor())
        .run()
        .await?;
    award_row(handle, &award.id).await
}

// ─────────────────────────── a card, figures ───────────────────────────

/// A staff card's records still standing and the badges it holds.
pub async fn of_card(ctx: &Ctx, card: &str) -> Result<OfCard> {
    let handle = ctx.handle();
    let card = staff_card(handle, card).await?;
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RECORD_FIELDS} FROM training_record
                 WHERE employee = type::record('employees', $card) AND replaced_by = NONE
                 ORDER BY completed_on DESC LIMIT 200;
             SELECT {AWARD_FIELDS} FROM badge_award
                 WHERE employee = type::record('employees', $card) AND revoked_at = NONE
                 ORDER BY awarded_at DESC;"
        ))
        .bind(("card", card.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RecordRow> = found.take(0).map_err(AppError::from)?;
    let badges: Vec<Award> = found.take(1).map_err(AppError::from)?;
    let today = ctx.today().date;
    let records: Vec<Record> = rows.into_iter().map(|row| shown(row, today)).collect();
    let courses = crate::assign::courses_for(ctx, &card).await?;
    let competence = crate::competence::on_card(ctx, &card).await?;
    Ok(OfCard {
        id: card,
        any: !records.is_empty()
            || !badges.is_empty()
            || !courses.is_empty()
            || !competence.is_empty(),
        records,
        badges,
        courses,
        competence,
    })
}

/// Hours from one figures row. A decimal is its digits: text, or the number's
/// own text. A float would turn 2^53+1 into the even integer below it.
fn hours_of(value: &serde_json::Value) -> Option<Decimal> {
    match value {
        serde_json::Value::String(text) => text.parse().ok(),
        serde_json::Value::Number(number) => number.to_string().parse().ok(),
        _ => None,
    }
}

/// A year's figures, read, never kept: the records completed in it and their
/// hours, and the certificates that had expired by its end with no record
/// replacing them.
pub async fn figures(handle: &Handle, year: i32) -> Result<Figures> {
    let (from, to) = (format!("{year}-01-01"), format!("{year}-12-31"));
    let mut found = handle
        .conn()
        .query(
            "SELECT IF training = NONE THEN 0dec ELSE training.hours END AS hours
                 FROM training_record
                 WHERE completed_on >= $from AND completed_on <= $to AND replaced_by = NONE;
             SELECT VALUE record::id(id) FROM training_record
                 WHERE replaced_by = NONE AND expires_on != NONE AND expires_on <= $to
                   AND expires_on >= $from;",
        )
        .bind(("from", from))
        .bind(("to", to))
        .await
        .map_err(AppError::from)?;
    let done: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let expired: Vec<String> = found.take(1).map_err(AppError::from)?;
    let hours = done.iter().filter_map(|row| hours_of(&row["hours"])).sum();
    Ok(Figures {
        year,
        completed: done.len(),
        hours,
        expired: expired.len(),
    })
}

// ─────────────────────────────── the bell ───────────────────────────────

/// The four rules of the bell: a certificate due within 30 days, and one
/// expired, each told to the person and to their manager, once a certificate
/// and window (the row's id names both).
pub async fn bell_rules(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    let due = "replaced_by = NONE AND expires_on != NONE AND expires_on >= $today \
               AND expires_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 30d, '%Y-%m-%d')";
    let expired = "replaced_by = NONE AND expires_on != NONE AND expires_on < $today";
    let person = "employee.user != NONE";
    let manager = "employee.manager != NONE AND employee.manager.user != NONE";
    for (key, name, window, which, to, code) in [
        (
            "trainings.expiring",
            "A certificate expiring",
            "due",
            due,
            ("employee.user", person),
            "trainings.alert.expiring",
        ),
        (
            "trainings.expiring_manager",
            "A certificate of somebody of yours expiring",
            "due",
            due,
            ("employee.manager.user", manager),
            "trainings.alert.expiring_theirs",
        ),
        (
            "trainings.expired",
            "A certificate expired",
            "expired",
            expired,
            ("employee.user", person),
            "trainings.alert.expired",
        ),
        (
            "trainings.expired_manager",
            "A certificate of somebody of yours expired",
            "expired",
            expired,
            ("employee.manager.user", manager),
            "trainings.alert.expired_theirs",
        ),
    ] {
        let (to, whose) = to;
        ensure_rule(
            handle,
            NewRule {
                key: key.into(),
                name: name.into(),
                query: format!(
                    "SELECT string::concat(record::id(id), '@{window}') AS id, \
                     employee.name AS name, IF training = NONE THEN title ELSE training.title END AS title, \
                     expires_on AS due, record::id({to}) AS to FROM training_record \
                     WHERE {which} AND {whose}"
                ),
                code: code.into(),
                level: Some(Level::Warning),
                role: Some(Role::Manager),
                link: Some("screen:trainings.records".into()),
            },
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    use super::hours_of;

    #[test]
    fn hours_are_a_decimal_not_a_float() {
        // 2^53 + 1 is an integer a float cannot hold. The digits are the value.
        let wide: serde_json::Value =
            serde_json::from_str(r#"{"hours":9007199254740993}"#).expect("json");
        let hours = hours_of(&wide["hours"]).expect("a decimal");
        assert_eq!(hours, Decimal::from(9_007_199_254_740_993_u64));
        assert_eq!(
            hours_of(&serde_json::json!("1.50"))
                .expect("text")
                .to_string(),
            "1.50"
        );
    }
}
