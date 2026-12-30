//! The announcement board (spec 128): announcements for everybody, a
//! department or a team, from a day until a day; their audience read when
//! they are shown, never copied; pinned ones on the first screen; a receipt
//! the first time somebody opens one; the audience told once, on its first
//! day; changed only before that day, withdrawn after, never deleted.

use chrono::NaiveDate;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::notify::{Message, To};
use xlarge_platform::page::{Cursor, Listing};
use xlarge_platform::wire::tidy;

use crate::model::{
    Announcement, AnnouncementRow, At, Change, Filter, NewAnnouncement, Reader, Receipts,
};

const FIELDS: &str = "record::id(id) AS id, title, body, audience, target, from_on, until_on, \
     pinned, withdrawn_on, record::id(written_by) AS written_by, fn::named(written_by) AS writer_email, \
     created_at, version";

const STALE: &str = "{\"code\":\"communication.stale\",\"field\":\"version\"}";

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct ReadAt {
    person: String,
    at: chrono::DateTime<chrono::Utc>,
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "communication.admin")
}

fn standing(row: &AnnouncementRow, today: &str) -> String {
    if row.withdrawn_on.is_some() {
        "withdrawn".into()
    } else if row.from_on.as_str() > today {
        "coming".into()
    } else if row.until_on.as_deref().is_some_and(|until| until < today) {
        "ended".into()
    } else {
        "running".into()
    }
}

/// How many rows one pass reads while it fills a page. The page itself is at
/// most 200; a pass is shorter so a run of rows this person cannot see does
/// not have to be the whole table.
const SCAN: usize = 100;

const SCAN_ORDER: &str = "ORDER BY from_on DESC, created_at DESC, id DESC LIMIT 100 TIMEOUT 30s";

/// Pinned and running today. The list shows these first, then everything else
/// in the same date order. `list` reads them as their own pass so a newer
/// unpinned row cannot push an older pinned one off the page.
const PINNED_RUNNING: &str = "pinned = true AND withdrawn_on = NONE AND from_on <= $today \
     AND (until_on = NONE OR until_on >= $today)";

/// The row after the one the previous page ended on: first day, then the
/// moment it was written, then its id. A new row above that place does not
/// move the rows already passed.
const AFTER_KEY: &str = "(from_on < $after_from \
     OR (from_on = $after_from AND created_at < <datetime> $after_at) \
     OR (from_on = $after_from AND created_at = <datetime> $after_at \
         AND id < type::record('announcement', $after_id)))";

#[derive(Clone, Copy)]
enum Phase {
    /// Pinned announcements that are running.
    Pinned,
    /// Everything that pass does not already show.
    Rest,
    /// One pass, in date order, when nothing is pulled in front.
    Plain,
}

struct Place {
    from_on: String,
    created_at: chrono::DateTime<chrono::Utc>,
    id: String,
}

fn encode_place(phase: Phase, row: &AnnouncementRow) -> String {
    let mark = match phase {
        Phase::Pinned => "p",
        Phase::Rest => "r",
        Phase::Plain => "a",
    };
    Cursor {
        id: row.id.clone(),
        sort: Some(format!(
            "{mark}\u{1}{}\u{1}{}",
            row.from_on,
            row.created_at.to_rfc3339()
        )),
    }
    .encode()
}

fn decode_place(text: &str) -> Result<(Phase, Place)> {
    let bad = || AppError::new("page.bad_cursor").on_field("cursor");
    let cursor = Cursor::decode(text)?;
    let sort = cursor.sort.as_deref().ok_or_else(bad)?;
    let mut parts = sort.split('\u{1}');
    let phase = match parts.next() {
        Some("p") => Phase::Pinned,
        Some("r") => Phase::Rest,
        Some("a") => Phase::Plain,
        _ => return Err(bad()),
    };
    let from_on = parts.next().ok_or_else(bad)?;
    let at = parts.next().ok_or_else(bad)?;
    if parts.next().is_some() || from_on.len() != 10 {
        return Err(bad());
    }
    let created_at = chrono::DateTime::parse_from_rfc3339(at)
        .map_err(|_| bad())?
        .with_timezone(&chrono::Utc);
    Ok((
        phase,
        Place {
            from_on: from_on.to_string(),
            created_at,
            id: cursor.id,
        },
    ))
}

fn follow(phase: Phase) -> Option<Phase> {
    match phase {
        Phase::Pinned => Some(Phase::Rest),
        Phase::Rest | Phase::Plain => None,
    }
}

async fn batch(
    handle: &Handle,
    phase: Phase,
    today: &str,
    after: Option<&Place>,
) -> Result<Vec<AnnouncementRow>> {
    // The statement is the argument, not a local named later. The tenant scan
    // only trusts a query body it can see is this code's own words.
    let mut query = match (phase, after.is_some()) {
        (Phase::Pinned, false) => handle.conn().query(format!(
            "SELECT {FIELDS} FROM announcement WHERE {PINNED_RUNNING} {SCAN_ORDER}"
        )),
        (Phase::Pinned, true) => handle.conn().query(format!(
            "SELECT {FIELDS} FROM announcement WHERE {PINNED_RUNNING} AND {AFTER_KEY} {SCAN_ORDER}"
        )),
        (Phase::Rest, false) => handle.conn().query(format!(
            "SELECT {FIELDS} FROM announcement WHERE NOT ({PINNED_RUNNING}) {SCAN_ORDER}"
        )),
        (Phase::Rest, true) => handle.conn().query(format!(
            "SELECT {FIELDS} FROM announcement WHERE NOT ({PINNED_RUNNING}) AND {AFTER_KEY} {SCAN_ORDER}"
        )),
        (Phase::Plain, false) => handle
            .conn()
            .query(format!("SELECT {FIELDS} FROM announcement {SCAN_ORDER}")),
        (Phase::Plain, true) => handle.conn().query(format!(
            "SELECT {FIELDS} FROM announcement WHERE {AFTER_KEY} {SCAN_ORDER}"
        )),
    };
    if matches!(phase, Phase::Pinned | Phase::Rest) {
        query = query.bind(("today", today.to_string()));
    }
    if let Some(after) = after {
        query = query
            .bind(("after_from", after.from_on.clone()))
            .bind(("after_at", after.created_at.to_rfc3339()))
            .bind(("after_id", after.id.clone()));
    }
    let mut found = query.await.map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn on_the_board(
    ctx: &Ctx,
    row: &AnnouncementRow,
    show: &str,
    day: &str,
    typed: &Option<String>,
) -> Result<bool> {
    let standing = standing(row, day);
    let wanted = match show {
        "all" => true,
        "mine" => row.written_by == ctx.actor(),
        other => standing == other,
    };
    if !wanted
        || typed.as_ref().is_some_and(|typed| {
            !xlarge_platform::import::fold(&row.title).contains(typed.as_str())
        })
    {
        return Ok(false);
    }
    sees(ctx, row).await
}

pub async fn row(handle: &Handle, id: &str) -> Result<AnnouncementRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('announcement', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<AnnouncementRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("communication.no_such_announcement").with("id", id))
}

/// Whether one person is in an announcement's audience: everybody, the
/// department their staff card is in, or a team they are on; read through
/// those modules' doors each time.
async fn reaches(ctx: &Ctx, row: &AnnouncementRow, person: &str) -> Result<bool> {
    let handle = ctx.handle();
    Ok(match (row.audience.as_str(), row.target.as_deref()) {
        ("department", Some(department)) if ctx.workspace_has("employees") => {
            xlarge_module_employees::published::department_of_user(handle, person)
                .await?
                .as_deref()
                == Some(department)
        }
        ("team", Some(team)) if ctx.workspace_has("teams") => {
            xlarge_module_teams::published::members_of(handle, team)
                .await?
                .iter()
                .any(|member| member == person)
        }
        ("all", _) => true,
        _ => false,
    })
}

/// Everybody an announcement reaches, as accounts.
async fn audience(ctx: &Ctx, row: &AnnouncementRow) -> Result<Vec<String>> {
    let handle = ctx.handle();
    Ok(match (row.audience.as_str(), row.target.as_deref()) {
        ("department", Some(department)) if ctx.workspace_has("employees") => {
            xlarge_module_employees::published::users_in_department(handle, department).await?
        }
        ("team", Some(team)) if ctx.workspace_has("teams") => {
            xlarge_module_teams::published::members_of(handle, team).await?
        }
        ("all", _) => xlarge_platform::identity::list_users(handle)
            .await?
            .into_iter()
            .filter(|user| !matches!(user.state.as_str(), "disabled" | "deleted"))
            .map(|user| user.id)
            .collect(),
        _ => Vec::new(),
    })
}

async fn mine_read(handle: &Handle, me: &str) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(announcement) FROM announcement_read
                 WHERE reader = type::record('app_user', $me)",
        )
        .bind(("me", me.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn for_whom(ctx: &Ctx, row: &AnnouncementRow) -> Result<Option<String>> {
    let handle = ctx.handle();
    Ok(match (row.audience.as_str(), row.target.as_deref()) {
        ("department", Some(id)) if ctx.workspace_has("departments") => {
            xlarge_module_departments::published::by_id(handle, id)
                .await?
                .map(|department| department.name)
        }
        ("team", Some(id)) if ctx.workspace_has("teams") => {
            xlarge_module_teams::published::name_of(handle, id).await?
        }
        _ => None,
    })
}

async fn shown(ctx: &Ctx, row: AnnouncementRow, read: bool) -> Result<Announcement> {
    let standing = standing(&row, &today(ctx));
    let mine = row.written_by == ctx.actor();
    let may = may_change(ctx, &row).is_ok();
    Ok(Announcement {
        for_whom: for_whom(ctx, &row).await?,
        read,
        may_change: may && standing == "coming",
        may_withdraw: may && not_withdrawn(&standing).is_ok(),
        mine,
        standing,
        row,
    })
}

/// Whether this person may see an announcement: in its audience, or its
/// writer, or a manager.
async fn sees(ctx: &Ctx, row: &AnnouncementRow) -> Result<bool> {
    Ok(row.written_by == ctx.actor() || is_admin(ctx) || reaches(ctx, row, ctx.actor()).await?)
}

/// The board as this person sees it: running ones (the default), coming,
/// ended, the ones they wrote, or all; pinned first, then the latest;
/// searched by title. The cursor is the last row of the page, so a row
/// written above it does not move the next page, and nothing stops at 500.
pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<Announcement>> {
    let size = filter
        .limit
        .and_then(|limit| usize::try_from(limit).ok())
        .filter(|limit| (1..=200).contains(limit))
        .unwrap_or(100);
    let show = tidy(filter.show).unwrap_or_else(|| "running".into());
    let splits = matches!(show.as_str(), "running" | "all" | "mine");
    let single = matches!(show.as_str(), "coming" | "ended" | "withdrawn");
    if !splits && !single {
        return Ok(Listing {
            rows: Vec::new(),
            next_cursor: None,
        });
    }
    let (mut phase, mut after) = match filter.cursor.as_deref() {
        None => (if splits { Phase::Pinned } else { Phase::Plain }, None),
        Some(text) => {
            let (phase, place) = decode_place(text)?;
            let fits = match phase {
                Phase::Pinned | Phase::Rest => splits,
                Phase::Plain => single,
            };
            if !fits {
                return Err(AppError::new("page.bad_cursor").on_field("cursor"));
            }
            (phase, Some(place))
        }
    };
    let day = today(ctx);
    let read = mine_read(ctx.handle(), ctx.actor()).await?;
    let typed = tidy(filter.query).map(|query| xlarge_platform::import::fold(&query));
    let mut kept: Vec<(Phase, AnnouncementRow)> = Vec::new();
    for _ in 0..10_000 {
        if kept.len() > size {
            break;
        }
        let found = batch(ctx.handle(), phase, &day, after.as_ref()).await?;
        if found.is_empty() {
            match follow(phase) {
                Some(next) => {
                    phase = next;
                    after = None;
                    continue;
                }
                None => break,
            }
        }
        let full = found.len() == SCAN;
        let mut last = None;
        let mut stop = false;
        for row in found {
            last = Some(Place {
                from_on: row.from_on.clone(),
                created_at: row.created_at,
                id: row.id.clone(),
            });
            if !on_the_board(ctx, &row, &show, &day, &typed).await? {
                continue;
            }
            kept.push((phase, row));
            if kept.len() > size {
                stop = true;
                break;
            }
        }
        if stop {
            break;
        }
        if after.as_ref().is_some_and(|prev| {
            last.as_ref()
                .is_some_and(|next| next.id == prev.id && next.from_on == prev.from_on)
        }) {
            break;
        }
        after = last;
        if !full {
            match follow(phase) {
                Some(next) => {
                    phase = next;
                    after = None;
                }
                None => break,
            }
        }
    }
    let more = kept.len() > size;
    if more {
        kept.truncate(size);
    }
    let next_cursor = more.then(|| {
        let (phase, row) = kept.last().expect("a full page has a last row");
        encode_place(*phase, row)
    });
    let mut rows = Vec::with_capacity(kept.len());
    for (_, row) in kept {
        let was_read = read.contains(&row.id);
        rows.push(shown(ctx, row, was_read).await?);
    }
    Ok(Listing { rows, next_cursor })
}

/// The board whole, as `list` pages it.
pub async fn board(ctx: &Ctx, filter: Filter) -> Result<Vec<Announcement>> {
    let mut filter = filter;
    filter.cursor = None;
    filter.limit = Some(200);
    let mut all = Vec::new();
    for _ in 0..10_000 {
        let page = list(ctx, filter.clone()).await?;
        let next = page.next_cursor.clone();
        all.extend(page.rows);
        match next {
            Some(cursor) => filter.cursor = Some(cursor),
            None => break,
        }
    }
    Ok(all)
}

/// The pinned ones running today that this person is in the audience of,
/// for the first screen.
pub async fn pinned(ctx: &Ctx) -> Result<Vec<Announcement>> {
    let handle = ctx.handle();
    let read = mine_read(handle, ctx.actor()).await?;
    let day = today(ctx);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM announcement WHERE {PINNED_RUNNING}
             ORDER BY from_on DESC, created_at DESC, id DESC TIMEOUT 30s"
        ))
        .bind(("today", day))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<AnnouncementRow> = found.take(0).map_err(AppError::from)?;
    let mut out = Vec::new();
    for row in rows {
        if !reaches(ctx, &row, ctx.actor()).await? {
            continue;
        }
        let was_read = read.contains(&row.id);
        out.push(shown(ctx, row, was_read).await?);
    }
    Ok(out)
}

/// One announcement, opened: a receipt written the first time this person
/// opens one running (912); another's is one not there.
pub async fn open(ctx: &Ctx, id: &str) -> Result<Announcement> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    if !sees(ctx, &row).await? {
        return Err(AppError::not_found("communication.no_such_announcement").with("id", id));
    }
    let running = standing(&row, &today(ctx)) == "running";
    if running && reaches(ctx, &row, ctx.actor()).await? {
        // One row an announcement and an account, its id both: two opens at
        // once meet on it, and the second finds it there.
        let written = handle
            .guarded(
                "IF !record::exists(type::record('announcement_read', [$announcement, $me])) {
                     CREATE type::record('announcement_read', [$announcement, $me]) SET
                         announcement = type::record('announcement', $announcement),
                         reader = type::record('app_user', $me);
                 };",
            )
            .bind("announcement", &row.id)
            .bind("me", ctx.actor())
            .run()
            .await;
        if let Err(err) = written
            && err.code != "db.duplicate"
        {
            return Err(err);
        }
    }
    let read = running && mine_read(handle, ctx.actor()).await?.contains(&row.id);
    shown(ctx, row, read).await
}

fn a_day(text: &str, field: &str) -> Result<String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("communication.bad_day").on_field(field))
}

fn checked(text: &str, field: &str, most: usize) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > most {
        return Err(AppError::new("communication.say_it").on_field(field));
    }
    Ok(text.to_string())
}

/// A new announcement: for everybody, a department of this workspace or a
/// team of it (943); from today unless said; its audience told on its first
/// day.
pub async fn create(ctx: &Ctx, input: NewAnnouncement) -> Result<Announcement> {
    let handle = ctx.handle();
    let title = checked(&input.title, "title", 200)?;
    let body = checked(&input.body, "body", 20000)?;
    let audience = tidy(input.audience).unwrap_or_else(|| "all".into());
    let target = match audience.as_str() {
        // An announcement for everybody names nobody, whatever was sent
        // (1035).
        "all" => None,
        "department" => {
            let id = tidy(input.department).ok_or_else(|| {
                AppError::new("communication.which_department").on_field("department")
            })?;
            let found = if ctx.workspace_has("departments") {
                xlarge_module_departments::published::by_id(handle, &id).await?
            } else {
                None
            };
            Some(
                found
                    .ok_or_else(|| {
                        AppError::not_found("communication.no_such_department")
                            .on_field("department")
                    })?
                    .id,
            )
        }
        "team" => {
            let id = tidy(input.team)
                .ok_or_else(|| AppError::new("communication.which_team").on_field("team"))?;
            if !ctx.workspace_has("teams")
                || xlarge_module_teams::published::name_of(handle, &id)
                    .await?
                    .is_none()
            {
                return Err(AppError::not_found("communication.no_such_team").on_field("team"));
            }
            Some(id)
        }
        _ => return Err(AppError::new("communication.audience").on_field("audience")),
    };
    let from = match tidy(input.from_on) {
        Some(day) => a_day(&day, "fromOn")?,
        None => today(ctx),
    };
    let until = tidy(input.until_on)
        .map(|day| a_day(&day, "untilOn"))
        .transpose()?;
    if until.as_ref().is_some_and(|until| *until < from) {
        return Err(AppError::new("communication.ends_before_it_begins").on_field("untilOn"));
    }
    let id = xlarge_platform::ids::new_id();
    handle
        .guarded(
            "CREATE type::record('announcement', $id) SET title = $title, body = $body,
                 audience = $audience, target = $target ?? NONE, from_on = $from,
                 until_on = $until ?? NONE, pinned = $pinned,
                 written_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("title", title)
        .bind("body", body)
        .bind("audience", &audience)
        .bind("target", target)
        .bind("from", from)
        .bind("until", until)
        .bind("pinned", input.pinned.unwrap_or(false))
        .bind("me", ctx.actor())
        .run()
        .await?;
    // The row is already kept. A failed bell is the hourly job's to retry;
    // handing that error back makes the caller insert another announcement.
    let _ = tell(ctx).await;
    open(ctx, &id).await
}

fn may_change(ctx: &Ctx, row: &AnnouncementRow) -> Result<()> {
    if row.written_by == ctx.actor() || is_admin(ctx) {
        Ok(())
    } else {
        Err(AppError::forbidden("communication.not_yours"))
    }
}

fn not_withdrawn(standing: &str) -> Result<()> {
    if standing == "withdrawn" {
        return Err(AppError::new("communication.withdrawn").on_field("pinned"));
    }
    Ok(())
}

/// Its words and days before its first day, or its pin while it runs, at
/// the version read; who wrote it never changes (923).
pub async fn update(ctx: &Ctx, change: Change) -> Result<Announcement> {
    let was = row(ctx.handle(), &change.id).await?;
    may_change(ctx, &was)?;
    let standing = standing(&was, &today(ctx));
    let words = change.title.is_some()
        || change.body.is_some()
        || change.from_on.is_some()
        || change.until_on.is_some();
    if words && standing != "coming" {
        return Err(AppError::new("communication.begun").on_field("fromOn"));
    }
    not_withdrawn(&standing)?;
    let title = change
        .title
        .as_deref()
        .map(|text| checked(text, "title", 200))
        .transpose()?;
    let body = change
        .body
        .as_deref()
        .map(|text| checked(text, "body", 20000))
        .transpose()?;
    let from = change
        .from_on
        .as_deref()
        .map(|day| a_day(day, "fromOn"))
        .transpose()?;
    let until = match change.until_on.clone() {
        Some(Some(day)) => Some(Some(a_day(&day, "untilOn")?)),
        Some(None) => Some(None),
        None => None,
    };
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('announcement', $id) SET
                 title = $title ?? title, body = $body ?? body, from_on = $from ?? from_on,
                 until_on = IF $set_until THEN $until ?? NONE ELSE until_on END,
                 pinned = $pinned ?? pinned, version = version + 1
             WHERE version = $version AND withdrawn_on = NONE RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("title", title)
        .bind("body", body)
        .bind("from", from)
        .bind("set_until", until.is_some())
        .bind("until", until.flatten())
        .bind("pinned", change.pinned)
        .run()
        .await?;
    open(ctx, &was.id).await
}

/// Withdrawn from today, at the version read; kept, never deleted.
pub async fn withdraw(ctx: &Ctx, at: At) -> Result<Announcement> {
    let was = row(ctx.handle(), &at.id).await?;
    may_change(ctx, &was)?;
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('announcement', $id) SET withdrawn_on = $today,
                 pinned = false, version = version + 1
             WHERE version = $version AND withdrawn_on = NONE RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .run()
        .await?;
    open(ctx, &was.id).await
}

/// Who of its audience has read it and who has not, by name: its writer's
/// or a manager's.
pub async fn receipts(ctx: &Ctx, id: &str) -> Result<Receipts> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    may_change(ctx, &row)?;
    let people = audience(ctx, &row).await?;
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(reader) AS person, at FROM announcement_read
                 WHERE announcement = type::record('announcement', $id)",
        )
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let read: Vec<ReadAt> = found.take(0).map_err(AppError::from)?;
    let mut readers = Vec::with_capacity(people.len());
    for person in &people {
        let user = xlarge_platform::identity::get_by_id(handle, person)
            .await
            .ok();
        let read_at = read
            .iter()
            .find(|one| one.person == *person)
            .map(|one| one.at);
        readers.push(Reader {
            person: person.clone(),
            email: user.as_ref().map(|user| user.email.clone()),
            name: user.map(|user| user.name),
            read_at,
        });
    }
    readers.sort_by_key(|one| one.read_at.is_none());
    Ok(Receipts {
        id: row.id,
        audience_count: readers.len(),
        read_count: readers.iter().filter(|one| one.read_at.is_some()).count(),
        readers,
    })
}

/// The bell: every announcement whose first day has come and whose audience
/// was not yet told is told, each person once, and marked told. Run by the
/// hourly job and when one is written. Answers how many were told of.
pub async fn tell(ctx: &Ctx) -> Result<usize> {
    let handle = ctx.handle();
    let day = today(ctx);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM announcement
                 WHERE told = false AND withdrawn_on = NONE AND from_on <= $today
                   AND (until_on = NONE OR until_on >= $today)"
        ))
        .bind(("today", day))
        .await
        .map_err(AppError::from)?;
    let due: Vec<AnnouncementRow> = found.take(0).map_err(AppError::from)?;
    let mut told = 0;
    for row in due {
        for person in audience(ctx, &row).await? {
            if person == row.written_by {
                continue;
            }
            xlarge_platform::notify::raise(
                handle,
                Message::to(To::Person(person.clone()), "communication.alert.new")
                    .with(serde_json::json!({ "title": row.title }))
                    .pointing_at("screen:communication.announcement")
                    .once_about(format!("communication.new@{person}"), row.id.clone()),
            )
            .await?;
        }
        handle
            .guarded("UPDATE type::record('announcement', $id) SET told = true;")
            .bind("id", &row.id)
            .run()
            .await?;
        told += 1;
    }
    Ok(told)
}
