//! Emergency plans by hazard (spec 126): each with its steps, assembly point
//! and who leads it; the drills held, as written, the plan's next drill due
//! its interval after the last; overdue banded, on the bell once a due day
//! and on the month; and the contact book.

use chrono::{Months, NaiveDate};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    Contact, ContactChange, ContactFilter, Drill, NewContact, NewDrill, NewPlan, Pickable, Plan,
    PlanChange, PlanFilter, PlanLine, PlanRow,
};

pub const HAZARDS: &[&str] = &[
    "fire",
    "earthquake",
    "flood",
    "chemical_spill",
    "gas_leak",
    "power_cut",
    "other",
];

pub const KINDS: &[&str] = &[
    "fire_brigade",
    "ambulance",
    "police",
    "gas",
    "electricity",
    "water",
    "doctor",
    "internal",
    "other",
];

const FIELDS: &str = "record::id(id) AS id, hazard, title, steps, assembly_point, \
     IF leader = NONE THEN NONE ELSE record::id(leader) END AS leader, leader.email AS leader_email, \
     interval_months, due_on, \
     { LET $plan = $this.id; \
         array::max((SELECT VALUE held_on FROM emergency_drill WHERE plan = $plan)) } AS last_drill_on, \
     written_on, active, record::id(created_by) AS created_by, version";

const CONTACT_FIELDS: &str = "record::id(id) AS id, kind, name, phone, note, \
     IF plan = NONE THEN NONE ELSE record::id(plan) END AS plan, plan.title AS plan_title, \
     archived, version, string::concat(kind, ' ', name) AS list_key";

const STALE: &str = "{\"code\":\"emergency.stale\",\"field\":\"version\"}";

fn today(ctx: &Ctx) -> NaiveDate {
    ctx.today().date
}

fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("emergency.bad_day").on_field(field))
}

/// A day and so many months on: the 31st of a short month is its last day.
pub fn months_on(day: NaiveDate, months: i64) -> NaiveDate {
    u32::try_from(months)
        .ok()
        .and_then(|months| day.checked_add_months(Months::new(months)))
        .unwrap_or(day)
}

fn standing(row: &PlanRow, today: NaiveDate) -> String {
    let due = NaiveDate::parse_from_str(&row.due_on, "%Y-%m-%d").unwrap_or(today);
    if !row.active {
        "put_away".into()
    } else if due < today {
        "overdue".into()
    } else if due <= today + chrono::Duration::days(30) {
        "due".into()
    } else {
        "ok".into()
    }
}

fn line(row: PlanRow, today: NaiveDate) -> PlanLine {
    PlanLine {
        standing: standing(&row, today),
        row,
    }
}

pub async fn row(handle: &Handle, id: &str) -> Result<PlanRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('emergency_plan', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<PlanRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("emergency.no_such_plan").with("id", id))
}

/// One plan, with a page of its drills and its contacts.
///
/// The drills are the latest 200, newest first. `drills_cursor` reads the
/// older ones; a plan with no older drill has none.
pub async fn plan(ctx: &Ctx, id: &str, cursor: Option<String>) -> Result<Plan> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let page = Page {
        cursor,
        limit: Some(200),
        query: None,
    };
    let drills = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "emergency_drill",
            fields: "record::id(id) AS id, held_on, participants, learnt, \
                     created_by.email AS written_by",
            order_by: "held_on",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: true,
            filter: &["plan = type::record('emergency_plan', $id)"],
        },
        &page,
        vec![("id", serde_json::json!(row.id.clone()))],
        |drill: &Drill| Cursor::at(drill.held_on.clone(), drill.id.clone()),
    )
    .await?;
    let drills_cursor = drills.next_cursor;
    let drills = drills.rows;
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {CONTACT_FIELDS} FROM emergency_contact
                 WHERE plan = type::record('emergency_plan', $id) AND archived = false
                 ORDER BY kind, name"
        ))
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let contacts: Vec<Contact> = found.take(0).map_err(AppError::from)?;
    Ok(Plan {
        line: line(row, today(ctx)),
        drills,
        drills_cursor,
        contacts,
    })
}

/// The plans, the latest first: those in use (the default), the overdue
/// among them, or all; searched by title and assembly point.
pub async fn plans(ctx: &Ctx, filter: PlanFilter) -> Result<Listing<PlanLine>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.standing).as_deref() {
        Some("all") => {}
        Some("overdue") => {
            conditions.push("active = true AND due_on < $today");
            binds.push((
                "today",
                serde_json::json!(today(ctx).format("%Y-%m-%d").to_string()),
            ));
        }
        _ => conditions.push("active = true"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(title) CONTAINS fn::fold_key($query)
              OR fn::fold_key(assembly_point ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "emergency_plan",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &PlanRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let day = today(ctx);
    Ok(Listing {
        rows: listing.rows.into_iter().map(|row| line(row, day)).collect(),
        next_cursor: listing.next_cursor,
    })
}

async fn person(ctx: &Ctx, email: &str) -> Result<String> {
    let user = xlarge_platform::identity::get_user(ctx.handle(), email.trim())
        .await
        .map_err(|_| AppError::not_found("emergency.no_such_person").on_field("leader"))?;
    if matches!(user.state.as_str(), "disabled" | "deleted") {
        return Err(AppError::new("emergency.no_such_person").on_field("leader"));
    }
    Ok(user.id)
}

fn checked(text: &str, field: &str, most: usize) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > most {
        return Err(AppError::new("emergency.say_it").on_field(field));
    }
    Ok(text.to_string())
}

fn interval(months: Option<i64>) -> Result<i64> {
    let months = months.unwrap_or(12);
    if !(1..=60).contains(&months) {
        return Err(AppError::new("emergency.bad_interval").on_field("intervalMonths"));
    }
    Ok(months)
}

/// A new plan, in use (1032): its first drill due its interval after the
/// day it was written.
pub async fn create(ctx: &Ctx, input: NewPlan) -> Result<Plan> {
    if !HAZARDS.contains(&input.hazard.as_str()) {
        return Err(AppError::new("emergency.no_such_hazard").on_field("hazard"));
    }
    let title = checked(&input.title, "title", 200)?;
    let months = interval(input.interval_months)?;
    let leader = match tidy(input.leader) {
        Some(email) => Some(person(ctx, &email).await?),
        None => None,
    };
    let written = today(ctx);
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('emergency_plan', $id) SET hazard = $hazard, title = $title,
                 steps = $steps ?? NONE, assembly_point = $assembly ?? NONE,
                 leader = IF ($leader ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $leader) END,
                 interval_months = $months, due_on = $due, written_on = $written,
                 created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("hazard", &input.hazard)
        .bind("title", title)
        .bind("steps", tidy(input.steps))
        .bind("assembly", tidy(input.assembly_point))
        .bind("leader", leader)
        .bind("months", months)
        .bind("due", months_on(written, months).format("%Y-%m-%d").to_string())
        .bind("written", written.format("%Y-%m-%d").to_string())
        .bind("me", ctx.actor())
        .run()
        .await?;
    plan(ctx, &id, None).await
}

/// A plan's words, who leads it, its interval or whether it is in use, at
/// the version read; who wrote it never changes (918). A new interval moves
/// the next drill to that long after the last.
pub async fn update(ctx: &Ctx, change: PlanChange) -> Result<Plan> {
    let was = row(ctx.handle(), &change.id).await?;
    let title = change
        .title
        .as_deref()
        .map(|title| checked(title, "title", 200))
        .transpose()?;
    let leader = match change.leader.clone().map(tidy) {
        Some(Some(email)) => Some(Some(person(ctx, &email).await?)),
        Some(None) => Some(None),
        None => None,
    };
    let due = match change.interval_months {
        Some(months) => {
            let months = interval(Some(months))?;
            let from = a_day(
                was.last_drill_on.as_deref().unwrap_or(&was.written_on),
                "intervalMonths",
            )?;
            Some(months_on(from, months).format("%Y-%m-%d").to_string())
        }
        None => None,
    };
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('emergency_plan', $id) SET
                 title = $title ?? title,
                 steps = IF $set_steps THEN $steps ?? NONE ELSE steps END,
                 assembly_point = IF $set_assembly THEN $assembly ?? NONE ELSE assembly_point END,
                 leader = IF $set_leader THEN
                     (IF ($leader ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $leader) END)
                     ELSE leader END,
                 interval_months = $months ?? interval_months, due_on = $due ?? due_on,
                 active = $active ?? active, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("title", title)
        .bind("set_steps", change.steps.is_some())
        .bind("steps", tidy(change.steps.flatten()))
        .bind("set_assembly", change.assembly_point.is_some())
        .bind("assembly", tidy(change.assembly_point.flatten()))
        .bind("set_leader", leader.is_some())
        .bind("leader", leader.flatten())
        .bind("months", change.interval_months)
        .bind("due", due)
        .bind("active", change.active)
        .run()
        .await?;
    plan(ctx, &was.id, None).await
}

/// A drill of a plan there is, on a day not yet to come (934): kept as
/// written; where it is the plan's latest, the next drill due its interval
/// after it, in the same statement; an earlier one never moves it (1049).
pub async fn add_drill(ctx: &Ctx, input: NewDrill) -> Result<Plan> {
    let was = row(ctx.handle(), &input.id).await?;
    let held = a_day(&input.held_on, "heldOn")?;
    if held > today(ctx) {
        return Err(AppError::new("emergency.not_yet").on_field("heldOn"));
    }
    let participants = input.participants.unwrap_or(0);
    if !(0..=100_000).contains(&participants) {
        return Err(AppError::new("emergency.bad_count").on_field("participants"));
    }
    let learnt = tidy(input.learnt)
        .map(|text| checked(&text, "learnt", 5000))
        .transpose()?;
    let due = months_on(held, was.interval_months)
        .format("%Y-%m-%d")
        .to_string();
    ctx.handle()
        .guarded(
            "CREATE emergency_drill SET plan = type::record('emergency_plan', $plan),
                 held_on = $held, participants = $participants, learnt = $learnt ?? NONE,
                 created_by = type::record('app_user', $me);
             LET $last = array::max((SELECT VALUE held_on FROM emergency_drill
                 WHERE plan = type::record('emergency_plan', $plan)));
             IF $last = $held {
                 UPDATE type::record('emergency_plan', $plan) SET due_on = $due,
                     version = version + 1;
             };",
        )
        .bind("plan", &was.id)
        .bind("held", held.format("%Y-%m-%d").to_string())
        .bind("participants", participants)
        .bind("learnt", learnt)
        .bind("due", due)
        .bind("me", ctx.actor())
        .run()
        .await?;
    plan(ctx, &was.id, None).await
}

// ───────────────────────────── contacts ─────────────────────────────

/// The contact book, by kind, then name, then id: in use, of a kind, searched
/// by name, phone and note. The search is in the query, so a match past the
/// first page is still found.
///
/// The shared page helper sorts by one stored column. Kind and name are two,
/// so the cursor compares `kind` then `name` itself, which is the same string
/// the row carries as `list_key`.
pub async fn contacts(handle: &Handle, filter: ContactFilter) -> Result<Listing<Contact>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = vec!["archived = false"];
    let mut binds = page.query_binds();
    if let Some(kind) = tidy(filter.kind).filter(|kind| kind != "all") {
        conditions.push("kind = $kind");
        binds.push(("kind", serde_json::Value::String(kind)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(name) CONTAINS fn::fold_key($query)
              OR fn::fold_key(phone) CONTAINS fn::fold_key($query)
              OR fn::fold_key(note ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    if let Some(at) = page.cursor.as_deref().map(Cursor::decode).transpose()? {
        let Some(sort) = at.sort else {
            return Err(AppError::new("page.bad_cursor").on_field("cursor"));
        };
        if at.id.is_empty() {
            return Err(AppError::new("page.bad_cursor").on_field("cursor"));
        }
        conditions.push(
            "(string::concat(kind, ' ', name) > $after \
              OR (string::concat(kind, ' ', name) = $after \
                  AND id > type::record('emergency_contact', $after_id)))",
        );
        binds.push(("after", serde_json::Value::String(sort)));
        binds.push(("after_id", serde_json::Value::String(at.id)));
    }
    let where_clause = format!("WHERE {}", conditions.join(" AND "));
    let timeout = xlarge_platform::db::read_timeout_clause();
    let _held = handle.list_rows(page.probe()).await?;
    let mut query = handle.conn().query(format!(
        "SELECT {CONTACT_FIELDS} FROM emergency_contact {where_clause}
         ORDER BY kind, name, id LIMIT $limit {timeout}"
    ));
    query = query.bind(("limit", page.probe()));
    for (name, value) in binds {
        query = query.bind((name, value));
    }
    let mut response = query.await.map_err(AppError::from)?;
    let rows: Vec<Contact> = response.take(0).map_err(AppError::from)?;
    Ok(Listing::from_probe(rows, &page, |row: &Contact| {
        Cursor::at(row.list_key.clone(), row.id.clone())
    }))
}

/// A contact, of a kind, with a phone; one plan's where it names one there
/// is (933).
pub async fn add_contact(ctx: &Ctx, input: NewContact) -> Result<Vec<Contact>> {
    if !KINDS.contains(&input.kind.as_str()) {
        return Err(AppError::new("emergency.no_such_kind").on_field("kind"));
    }
    let name = checked(&input.name, "name", 200)?;
    let phone = checked(&input.phone, "phone", 40)?;
    let plan = match tidy(input.plan) {
        Some(plan) => Some(row(ctx.handle(), &plan).await?.id),
        None => None,
    };
    ctx.handle()
        .guarded(
            "CREATE emergency_contact SET kind = $kind, name = $name, phone = $phone,
                 note = $note ?? NONE,
                 plan = IF ($plan ?? NONE) = NONE THEN NONE ELSE type::record('emergency_plan', $plan) END;",
        )
        .bind("kind", &input.kind)
        .bind("name", name)
        .bind("phone", phone)
        .bind("note", tidy(input.note))
        .bind("plan", plan)
        .run()
        .await?;
    Ok(contacts(ctx.handle(), ContactFilter::default()).await?.rows)
}

pub async fn update_contact(ctx: &Ctx, change: ContactChange) -> Result<Vec<Contact>> {
    let name = change
        .name
        .as_deref()
        .map(|name| checked(name, "name", 200))
        .transpose()?;
    let phone = change
        .phone
        .as_deref()
        .map(|phone| checked(phone, "phone", 40))
        .transpose()?;
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('emergency_contact', $id) SET
                 name = $name ?? name, phone = $phone ?? phone,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 archived = $archived ?? archived, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", change.id.trim())
        .bind("version", change.version)
        .bind("name", name)
        .bind("phone", phone)
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("archived", change.archived)
        .run()
        .await?;
    Ok(contacts(ctx.handle(), ContactFilter::default()).await?.rows)
}

/// Everybody who may sign in, to lead a plan.
pub async fn people(handle: &Handle, page: &Page) -> Result<Listing<Pickable>> {
    let listing = xlarge_platform::identity::people_for_work(handle, page).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Pickable {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

/// The drills due between two days, for the month (spec 111).
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, due_on AS day, title,
                    'screen:emergency.plan' AS screen, 'warning' AS tone
                 FROM emergency_plan
                 WHERE active = true AND due_on >= $from AND due_on <= $to
                 ORDER BY due_on",
        )
        .bind(("from", range.from))
        .bind(("to", range.to))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

/// The bell: a plan in use past its drill's due day, to the managers, once
/// for that day.
pub async fn bell_rules(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "emergency.drill_overdue".into(),
            name: "A plan's drill overdue".into(),
            query: "SELECT string::concat(record::id(id), '@', due_on) AS id, title, \
                    due_on AS due FROM emergency_plan WHERE active = true AND due_on < $today"
                .into(),
            code: "emergency.alert.drill_overdue".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:emergency.plans".into()),
        },
    )
    .await
    .map(|_| ())
}
