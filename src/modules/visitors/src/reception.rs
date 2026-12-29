//! Reception (spec 127): visitors expected for a day, checked in and out with
//! the server's time, or cancelled while expected; who is in the building,
//! read; and a visitor's name and company erased by the nightly sweep the
//! owner's days after their day (90 unless said).

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    At, Filter, NewVisit, Pickable, Settings, SettingsChange, Visit, VisitChange, VisitRow,
};

const FIELDS: &str = "record::id(id) AS id, name, company, purpose, \
     IF host = NONE THEN NONE ELSE record::id(host) END AS host, host.email AS host_email, \
     note, expected_on, state, in_at, out_at, erased, version";

const STALE: &str = "{\"code\":\"visitors.stale\",\"field\":\"version\"}";
const NOT_NOW: &str = "{\"code\":\"visitors.not_now\",\"field\":\"state\"}";

/// The most days a visitor is kept once their day has passed.
pub const KEEP_AT_MOST: i64 = 180;

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn shown(row: VisitRow) -> Visit {
    Visit {
        expected: row.state == "expected",
        inside: row.state == "in",
        row,
    }
}

pub async fn row(handle: &Handle, id: &str) -> Result<VisitRow> {
    let mut found = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('visit', $id)"))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<VisitRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("visitors.no_such_visit").with("id", id))
}

pub async fn visit(ctx: &Ctx, id: &str) -> Result<Visit> {
    Ok(shown(row(ctx.handle(), id).await?))
}

/// The visits: today's (the default), those in the building now, those
/// expected from today, or all; the latest first, searched by name and
/// company.
pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<Visit>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.show).as_deref() {
        Some("all") => {}
        Some("inside") => conditions.push("state = 'in'"),
        Some("expected") => {
            conditions.push("state = 'expected' AND expected_on >= $today");
            binds.push(("today", serde_json::json!(today(ctx))));
        }
        _ => {
            conditions.push("expected_on = $today");
            binds.push(("today", serde_json::json!(today(ctx))));
        }
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(name) CONTAINS fn::fold_key($query)
              OR fn::fold_key(company ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "visit",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &VisitRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: listing.rows.into_iter().map(shown).collect(),
        next_cursor: listing.next_cursor,
    })
}

async fn person(ctx: &Ctx, email: &str) -> Result<String> {
    let user = xlarge_platform::identity::get_user(ctx.handle(), email.trim())
        .await
        .map_err(|_| AppError::not_found("visitors.no_such_person").on_field("host"))?;
    if matches!(user.state.as_str(), "disabled" | "deleted") {
        return Err(AppError::new("visitors.no_such_person").on_field("host"));
    }
    Ok(user.id)
}

fn checked_name(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 {
        return Err(AppError::new("visitors.say_who").on_field("name"));
    }
    Ok(text.to_string())
}

/// A visitor expected on a day, today unless given.
pub async fn expect(ctx: &Ctx, input: NewVisit) -> Result<Visit> {
    let name = checked_name(&input.name)?;
    let day = match tidy(input.expected_on) {
        Some(day) => chrono::NaiveDate::parse_from_str(day.trim(), "%Y-%m-%d")
            .map_err(|_| AppError::new("visitors.bad_day").on_field("expectedOn"))?
            .format("%Y-%m-%d")
            .to_string(),
        None => today(ctx),
    };
    let host = match tidy(input.host) {
        Some(email) => Some(person(ctx, &email).await?),
        None => None,
    };
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('visit', $id) SET name = $name, company = $company ?? NONE,
                 purpose = $purpose ?? NONE, note = $note ?? NONE, expected_on = $day,
                 host = IF ($host ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $host) END,
                 created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("name", name)
        .bind("company", tidy(input.company))
        .bind("purpose", tidy(input.purpose))
        .bind("note", tidy(input.note))
        .bind("day", day)
        .bind("host", host)
        .bind("me", ctx.actor())
        .run()
        .await?;
    visit(ctx, &id).await
}

/// A visit's words or host at the version read; its state never moves here
/// (922).
pub async fn update(ctx: &Ctx, change: VisitChange) -> Result<Visit> {
    let was = row(ctx.handle(), &change.id).await?;
    if was.erased {
        return Err(AppError::new("visitors.erased").on_field("name"));
    }
    let name = change.name.as_deref().map(checked_name).transpose()?;
    let host = match change.host.clone().map(tidy) {
        Some(Some(email)) => Some(Some(person(ctx, &email).await?)),
        Some(None) => Some(None),
        None => None,
    };
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('visit', $id) SET
                 name = $name ?? name,
                 company = IF $set_company THEN $company ?? NONE ELSE company END,
                 purpose = IF $set_purpose THEN $purpose ?? NONE ELSE purpose END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 host = IF $set_host THEN
                     (IF ($host ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $host) END)
                     ELSE host END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("name", name)
        .bind("set_company", change.company.is_some())
        .bind("company", tidy(change.company.flatten()))
        .bind("set_purpose", change.purpose.is_some())
        .bind("purpose", tidy(change.purpose.flatten()))
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("set_host", host.is_some())
        .bind("host", host.flatten())
        .run()
        .await?;
    visit(ctx, &was.id).await
}

/// A move from the state it must be in, at the version read, the moment the
/// server's (956 to 958): a second check-in, a check-out before one, or a
/// cancellation once in, changes nothing and says so.
async fn step(ctx: &Ctx, at: At, from: &str, to: &str, stamp: &str) -> Result<Visit> {
    let was = row(ctx.handle(), &at.id).await?;
    if was.state != from {
        return Err(AppError::new("visitors.not_now").on_field("state"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $moved = (UPDATE type::record('visit', $id) SET state = $to,
                 in_at = IF $stamp = 'in' THEN time::now() ELSE in_at END,
                 out_at = IF $stamp = 'out' THEN time::now() ELSE out_at END,
                 version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 LET $state = (SELECT VALUE state FROM ONLY type::record('visit', $id));
                 IF $state != $from {{ THROW '{NOT_NOW}' }};
                 THROW '{STALE}';
             }};"
        ))
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("from", from)
        .bind("to", to)
        .bind("stamp", stamp)
        .run()
        .await?;
    visit(ctx, &was.id).await
}

/// Tell the host, once, without the visitor's name. `true` when this call
/// is the one that raised the notice. A repeat about the same visit raises
/// nothing, which is how a second check-in stays a refusal.
async fn tell_host(ctx: &Ctx, visit: &Visit) -> Result<bool> {
    let Some(host) = visit.row.host.clone() else {
        return Ok(false);
    };
    if host == ctx.actor() {
        return Ok(false);
    }
    let raised = xlarge_platform::notify::raise(
        ctx.handle(),
        xlarge_platform::notify::Message::to(
            xlarge_platform::notify::To::Person(host.clone()),
            "visitors.alert.arrived",
        )
        .pointing_at("screen:visitors.visit")
        .once_about(format!("visitors.arrived@{host}"), visit.row.id.clone())
        .sent_by(ctx.actor().to_string()),
    )
    .await?;
    Ok(raised.is_some())
}

/// Checked in; whom they visit is told, once, without the visitor's name,
/// which a notice would keep past the sweep.
///
/// The visit is committed before the notice. If the notice fails, a retry
/// finds the visitor already in and raises it then. A retry after a notice
/// that did land is `visitors.not_now`, because the notice is once per visit.
pub async fn check_in(ctx: &Ctx, at: At) -> Result<Visit> {
    let id = at.id.clone();
    match step(ctx, at, "expected", "in", "in").await {
        Ok(now) => {
            tell_host(ctx, &now).await?;
            Ok(now)
        }
        Err(err) if err.code == "visitors.not_now" => {
            let was = row(ctx.handle(), &id).await?;
            if was.state == "in" {
                let visit = shown(was);
                if tell_host(ctx, &visit).await? {
                    return Ok(visit);
                }
            }
            Err(err)
        }
        Err(err) => Err(err),
    }
}

pub async fn check_out(ctx: &Ctx, at: At) -> Result<Visit> {
    step(ctx, at, "in", "out", "out").await
}

pub async fn cancel(ctx: &Ctx, at: At) -> Result<Visit> {
    step(ctx, at, "expected", "cancelled", "none").await
}

/// Everybody who may sign in, to be visited.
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

// ───────────────────────────── keeping ─────────────────────────────

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let mut found = handle
        .conn()
        .query("SELECT keep_days, version FROM type::record('visitors_settings', 'the')")
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or(Settings {
        keep_days: 90,
        version: 0,
    }))
}

/// How many days a visitor is kept once their day has passed: the owner's
/// alone, 1 to 180.
pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    if ctx.role() != xlarge_platform::identity::Role::Owner {
        return Err(AppError::forbidden("visitors.owner_sets_this"));
    }
    if !(1..=KEEP_AT_MOST).contains(&change.keep_days) {
        return Err(AppError::new("visitors.bad_keep_days").on_field("keepDays"));
    }
    let guarded = if change.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('visitors_settings', 'the')) {{ THROW '{STALE}' }};
             CREATE type::record('visitors_settings', 'the') SET keep_days = $days;"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('visitors_settings', 'the')
                 SET keep_days = $days, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("days", change.keep_days)
        .bind("version", change.version)
        .run()
        .await?;
    settings(ctx.handle()).await
}

/// The nightly sweep: every visit whose day is more than the keeping period
/// gone and that is no longer in the building, its name, company, purpose
/// and note erased; the row kept for the counts. Answers how many.
pub async fn sweep(ctx: &Ctx) -> Result<usize> {
    let handle = ctx.handle();
    let days = settings(handle).await?.keep_days;
    let cutoff = (ctx.today().date - chrono::Duration::days(days))
        .format("%Y-%m-%d")
        .to_string();
    let mut swept = handle
        .guarded(
            "UPDATE visit SET name = 'Erased', company = NONE, purpose = NONE, note = NONE,
                 erased = true, version = version + 1
             WHERE erased = false AND state != 'in' AND expected_on < $cutoff
             RETURN VALUE record::id(id);",
        )
        .bind("cutoff", cutoff)
        .run()
        .await?;
    let ids: Vec<String> = swept.take(0)?;
    Ok(ids.len())
}
