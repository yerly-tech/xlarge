//! Teams (spec 111): a name, a lead and members, people who sign in.
//!
//! How many a team has and who they are is read from the team when it is
//! read (904, 905): names are the accounts', never copied. A person is on a
//! team once (1030); taking one off says whether they were (916).

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{Membership, NewTeam, Pickable, TakenOff, Team, TeamChange};

const FIELDS: &str = "record::id(id) AS id, name, \
     IF lead = NONE THEN NONE ELSE { id: record::id(lead), email: lead.email, name: lead.name } END AS lead, \
     members.map(|$m| { id: record::id($m), email: $m.email, name: $m.name }) AS members, \
     IF lead = NONE THEN NONE ELSE lead.email END AS lead_email, \
     array::len(members) AS count, active, created_at, version";

pub async fn team(handle: &Handle, id: &str) -> Result<Team> {
    let mut found = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('team', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<Team> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("teams.no_such_team").with("id", id))
}

/// The teams, by name, searched by name.
pub async fn list(handle: &Handle, page: Page) -> Result<Listing<Team>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "team",
            fields: FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Team| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

/// A person of this workspace who may sign in, by address or account id.
pub async fn person(handle: &Handle, named: &str) -> Result<String> {
    let named = named.trim().trim_start_matches("app_user:");
    let found = if named.contains('@') {
        xlarge_platform::identity::get_user(handle, named).await
    } else {
        xlarge_platform::identity::get_by_id(handle, named).await
    };
    match found {
        Ok(user) if !matches!(user.state.as_str(), "disabled" | "deleted") => Ok(user.id),
        _ => Err(AppError::not_found("teams.no_such_person")
            .with("person", named)
            .on_field("person")),
    }
}

pub async fn create(ctx: &Ctx, input: NewTeam) -> Result<Team> {
    let handle = ctx.handle();
    let lead = match tidy(input.lead) {
        Some(lead) => Some(person(handle, &lead).await?),
        None => None,
    };
    let mut members = Vec::new();
    for named in input.members {
        if named.trim().is_empty() {
            continue;
        }
        let id = person(handle, &named).await?;
        if !members.contains(&id) {
            members.push(id);
        }
    }
    let id = ids::new_id();
    handle
        .guarded(
            "IF count(SELECT VALUE id FROM team WHERE name_key = fn::fold_key(string::trim($name))) > 0 {
                 THROW '{\"code\":\"teams.name_taken\",\"field\":\"name\"}'
             };
             CREATE type::record('team', $id) SET name = $name,
                 lead = IF $lead THEN type::record('app_user', $lead) ELSE NONE END,
                 members = $members.map(|$m| type::record('app_user', $m));",
        )
        .bind("id", &id)
        .bind("name", input.name.trim())
        .bind("lead", lead)
        .bind("members", &members)
        .run()
        .await?;
    team(handle, &id).await
}

pub async fn update(ctx: &Ctx, change: TeamChange) -> Result<Team> {
    let handle = ctx.handle();
    let was = team(handle, &change.id).await?;
    ctx.remember(&was);
    let lead = match change.lead {
        Some(Some(lead)) if !lead.trim().is_empty() => Some(Some(person(handle, &lead).await?)),
        Some(_) => Some(None),
        None => None,
    };
    let name = tidy(change.name);
    handle
        .guarded(
            "IF $check_name {
                 IF count(SELECT VALUE id FROM team WHERE name_key = fn::fold_key(string::trim($name)) AND id != type::record('team', $id)) > 0 {
                     THROW '{\"code\":\"teams.name_taken\",\"field\":\"name\"}'
                 };
             };
             LET $changed = (UPDATE type::record('team', $id) SET
                 name = $name ?? name,
                 lead = IF $set_lead THEN (IF $lead THEN type::record('app_user', $lead) ELSE NONE END) ELSE lead END,
                 active = $active ?? active,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"teams.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("check_name", name.is_some())
        .bind("name", name)
        .bind("set_lead", lead.is_some())
        .bind("lead", lead.flatten())
        .bind("active", change.active)
        .run()
        .await?;
    team(handle, &change.id).await
}

/// One more person on the team, refused when they are on it (1030).
pub async fn add_member(ctx: &Ctx, input: Membership) -> Result<Team> {
    let handle = ctx.handle();
    let was = team(handle, &input.id).await?;
    let id = person(handle, &input.person).await?;
    if was.members.iter().any(|member| member.id == id) {
        return Err(AppError::new("teams.already_member").on_field("person"));
    }
    // The schema caps a team at two hundred. Say so before the write, in this
    // module's code, rather than as a database assertion on `members`.
    if was.count >= 200 {
        return Err(AppError::new("teams.full").on_field("person"));
    }
    handle
        .guarded(
            "LET $who = type::record('app_user', $person);
             LET $team = type::record('team', $id);
             IF $who INSIDE $team.members {
                 THROW '{\"code\":\"teams.already_member\",\"field\":\"person\"}'
             };
             UPDATE $team SET members = array::append(members, $who), version = version + 1;",
        )
        .bind("id", &input.id)
        .bind("person", &id)
        .run()
        .await?;
    team(handle, &input.id).await
}

/// One person off the team: whether they were on it, and taking off one
/// who was not changes nothing (916).
pub async fn remove_member(ctx: &Ctx, input: Membership) -> Result<TakenOff> {
    let handle = ctx.handle();
    let was = team(handle, &input.id).await?;
    let id = person(handle, &input.person).await?;
    let removed = was.members.iter().any(|member| member.id == id);
    if removed {
        handle
            .guarded(
                "LET $who = type::record('app_user', $person);
                 UPDATE type::record('team', $id) SET
                     members = array::complement(members, [$who]), version = version + 1
                 WHERE $who INSIDE members;",
            )
            .bind("id", &input.id)
            .bind("person", &id)
            .run()
            .await?;
    }
    Ok(TakenOff {
        removed,
        team: team(handle, &input.id).await?,
    })
}

/// Everybody who may sign in, for a team's pickers.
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
