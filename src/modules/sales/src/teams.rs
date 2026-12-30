//! Sales teams (spec 178): a name, a leader and members, named on a quote, an
//! order, a lead or a deal.
//!
//! The link is this module's own row. A lead and a deal belong to crm, and crm
//! already uses sales, so a field on those tables would be a cycle. The quote
//! and the order show the team's name from this row; an order written from a
//! quote copies it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{ids, wire};

use crate::actions::{self, moved};

const FIELDS: &str = "record::id(id) AS id, name, \
     IF leader = NONE THEN NONE ELSE leader.email END AS leader, \
     { LET $team = id; (SELECT VALUE member.email FROM sales_team_member WHERE team = $team) } \
         AS members, \
     archived, version";

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Stored {
    id: String,
    name: String,
    leader: Option<String>,
    members: Vec<String>,
    archived: bool,
    version: i64,
}

/// A team as a list and a card show it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: String,
    pub name: String,
    pub leader: Option<String>,
    pub members: Vec<String>,
    /// The members on one line, for the list.
    pub people: String,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTeam {
    pub name: String,
    #[serde(default)]
    pub leader: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "wire::mentioned")]
    pub leader: Option<Option<String>>,
    #[serde(default, deserialize_with = "wire::mentioned")]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamMembers {
    pub id: String,
    pub version: i64,
    pub members: Vec<String>,
}

/// Name a team on a document, or clear it. `team` null clears it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssignTeam {
    pub kind: String,
    pub id: String,
    #[serde(default, deserialize_with = "wire::mentioned")]
    pub team: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamOf {
    pub id: String,
    pub kind: String,
}

/// Which document carries the team, and the team's name when one is named.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Placement {
    pub kind: String,
    pub id: String,
    pub team: Option<String>,
    pub team_name: Option<String>,
}

fn show(row: Stored) -> Team {
    let mut members = row.members;
    members.sort();
    let people = members.join(", ");
    Team {
        id: row.id,
        name: row.name,
        leader: row.leader,
        members,
        people,
        archived: row.archived,
        version: row.version,
    }
}

fn team_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::new("sales.team_name").on_field("name"));
    }
    Ok(name.to_string())
}

fn taken(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.duplicate"
        && mapped.params.get("index").map(String::as_str) == Some("sales_team_name")
    {
        return AppError::conflict("sales.team_taken").on_field("name");
    }
    mapped
}

fn kind_of(kind: &str) -> Result<&'static str> {
    match kind.trim() {
        "quote" => Ok("quote"),
        "order" => Ok("order"),
        "lead" => Ok("lead"),
        "deal" => Ok("deal"),
        _ => Err(AppError::new("sales.team_kind").on_field("kind")),
    }
}

/// The table of the documents of this kind.
pub(crate) fn table_of(kind: &str) -> Result<&'static str> {
    Ok(match kind_of(kind)? {
        "order" => "sales_order",
        "lead" => "crm_lead",
        "deal" => "crm_deal",
        kind => kind,
    })
}

async fn person(handle: &Handle, email: &str, field: &str) -> Result<String> {
    let email = email.trim();
    if email.is_empty() {
        return Err(AppError::new("field.required").on_field(field));
    }
    xlarge_platform::identity::get_user(handle, email)
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("sales.no_such_person")
                .with("email", email)
                .on_field(field)
        })
}

async fn one(handle: &Handle, id: &str) -> Result<Team> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('sales_team', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Stored> = response.take(0).map_err(AppError::from)?;
    found
        .map(show)
        .ok_or_else(|| AppError::not_found("sales.no_such_team"))
}

async fn live(handle: &Handle, id: &str) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        archived: bool,
    }
    let mut response = handle
        .conn()
        .query("SELECT archived FROM type::record('sales_team', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Row> = response.take(0).map_err(AppError::from)?;
    match found {
        None => Err(AppError::not_found("sales.no_such_team").on_field("team")),
        Some(row) if row.archived => Err(AppError::new("sales.team_archived").on_field("team")),
        Some(_) => Ok(()),
    }
}

pub async fn list(handle: &Handle, page: Page) -> Result<Listing<Team>> {
    let listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "sales_team",
            fields: FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &[],
        },
        &page,
        page.query_binds(),
        |row: &Stored| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: listing.rows.into_iter().map(show).collect(),
        next_cursor: listing.next_cursor,
    })
}

pub async fn add(handle: &Handle, input: NewTeam) -> Result<Team> {
    let name = team_name(&input.name)?;
    let leader = match input.leader.as_deref() {
        Some(email) => Some(person(handle, email, "leader").await?),
        None => None,
    };
    let id = ids::new_id();
    if let Err(err) = handle
        .guarded(
            "CREATE type::record('sales_team', $id) SET
                 name = $name,
                 leader = IF ($leader ?? NONE) = NONE THEN NONE
                          ELSE type::record('app_user', $leader) END;",
        )
        .bind("id", id.clone())
        .bind("name", name)
        .bind("leader", leader)
        .run()
        .await
    {
        if err.code == "db.duplicate" {
            return Err(AppError::conflict("sales.team_taken").on_field("name"));
        }
        return Err(err);
    }
    one(handle, &id).await
}

pub async fn update(handle: &Handle, change: TeamChange) -> Result<Team> {
    let name = match change.name.as_deref() {
        Some(name) => Some(team_name(name)?),
        None => None,
    };
    let leader = match &change.leader {
        Some(Some(email)) => Some(Some(person(handle, email, "leader").await?)),
        Some(None) => Some(None),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('sales_team', $id) SET
                 name = IF $set_name THEN $name ELSE name END,
                 leader = IF $set_leader = false THEN leader
                          ELSE IF ($leader ?? NONE) = NONE THEN NONE
                          ELSE type::record('app_user', $leader) END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN VALUE record::id(id)",
        )
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("set_name", name.is_some()))
        .bind(("name", name.unwrap_or_default()))
        .bind(("set_leader", leader.is_some()))
        .bind(("leader", leader.flatten()))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .await
        .map_err(taken)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    one(handle, &change.id).await
}

pub async fn set_members(handle: &Handle, input: TeamMembers) -> Result<Team> {
    let mut members = Vec::new();
    let mut seen = Vec::new();
    for email in &input.members {
        let id = person(handle, email, "members").await?;
        if !seen.contains(&id) {
            seen.push(id.clone());
            members.push(id);
        }
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('sales_team', $id)
                 SET version = version + 1 WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {
                 THROW '{\"code\":\"sales.stale\",\"field\":\"version\"}'
             };
             DELETE sales_team_member WHERE team = type::record('sales_team', $id);
             FOR $person IN $members {
                 CREATE sales_team_member SET
                     team = type::record('sales_team', $id),
                     member = type::record('app_user', $person);
             };",
        )
        .bind("id", input.id.clone())
        .bind("version", input.version)
        .bind("members", members)
        .run()
        .await?;
    one(handle, &input.id).await
}

/// The document must be one this request reads, and the answer is the company
/// its team is kept in. A lead or a deal is crm's own: one that is not there,
/// or is another company's, names the company the request works in.
async fn document(handle: &Handle, kind: &str, id: &str) -> Result<String> {
    if id.trim().is_empty() {
        return Err(AppError::new("field.required").on_field("id"));
    }
    match kind {
        "quote" => {
            actions::get(handle, id).await?;
        }
        "order" => {
            crate::orders::priced(handle, id).await?;
        }
        _ => {}
    }
    let record = company::reads_record(handle, table_of(kind)?, id.trim()).await?;
    company::kept_in(handle, record.flatten())
}

pub async fn of(handle: &Handle, kind: &str, id: &str) -> Result<Placement> {
    let kind = kind_of(kind)?;
    let company = document(handle, kind, id).await?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        team: String,
        team_name: String,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(team) AS team, team.name AS team_name
             FROM sales_team_on
             WHERE company = type::record('company', $company)
               AND kind = $kind AND document = $document{READ_AND} LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("company", company))
        .bind(("kind", kind.to_string()))
        .bind(("document", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Row> = response.take(0).map_err(AppError::from)?;
    Ok(Placement {
        kind: kind.to_string(),
        id: id.trim().to_string(),
        team: found.as_ref().map(|row| row.team.clone()),
        team_name: found.map(|row| row.team_name),
    })
}

pub async fn assign(handle: &Handle, input: AssignTeam) -> Result<Placement> {
    let kind = kind_of(&input.kind)?;
    let id = input.id.trim();
    let company = document(handle, kind, id).await?;
    let company = company::write_company(handle, Some(&company))?;
    let team = input
        .team
        .ok_or_else(|| AppError::new("field.required").on_field("team"))?;
    match team
        .as_deref()
        .map(str::trim)
        .filter(|team| !team.is_empty())
    {
        None => {
            handle
                .guarded(
                    "DELETE sales_team_on
                         WHERE company = type::record('company', $company)
                           AND kind = $kind AND document = $document;",
                )
                .bind("company", company)
                .bind("kind", kind.to_string())
                .bind("document", id.to_string())
                .run()
                .await?;
        }
        Some(team) => {
            live(handle, team).await?;
            handle
                .guarded(
                    "LET $kept = (SELECT VALUE record::id(id) FROM sales_team_on
                         WHERE company = type::record('company', $company)
                           AND kind = $kind AND document = $document)[0]
                         ?? [$kind, $document, $company];
                     UPSERT type::record('sales_team_on', $kept) SET
                         company = type::record('company', $company),
                         kind = $kind, document = $document,
                         team = type::record('sales_team', $team);",
                )
                .bind("company", company)
                .bind("kind", kind.to_string())
                .bind("document", id.to_string())
                .bind("team", team.to_string())
                .run()
                .await?;
        }
    }
    of(handle, kind, id).await
}

/// The company of the teams named on a record from before they kept one, given
/// once: the record's, or the first where it is gone.
pub(crate) async fn give_old_teams_a_company(handle: &Handle) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Old {
        kind: String,
        document: String,
    }
    let mut response = handle
        .conn()
        .query("SELECT kind, document FROM sales_team_on WHERE company = NONE")
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = response.take(0).map_err(AppError::from)?;
    if old.is_empty() {
        return Ok(());
    }
    let mut given: BTreeMap<String, String> = BTreeMap::new();
    if xlarge_platform::registry::tells_companies_apart(handle).await? {
        for Old { kind, document } in old {
            let found = company::reads_record(handle, table_of(&kind)?, &document).await?;
            if let Some(company) = found.flatten() {
                given.insert(format!("{kind}:{document}"), company);
            }
        }
    }
    handle
        .guarded(
            "UPDATE sales_team_on SET company = type::record('company',
                     $given[string::concat(kind, ':', document)] ?? 'the')
                 WHERE company = NONE;",
        )
        .bind("given", given)
        .run()
        .await?;
    Ok(())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.teams",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Sales teams: a name, a leader and members",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = wire::read(input)?;
                    actions::out(list(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "sales.team_of",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The sales team named on a quote, an order, a lead or a deal",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: TeamOf = wire::read(input)?;
                    actions::out(of(ctx.handle(), &asked.kind, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "sales.add_team",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a sales team",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTeam = wire::read(input)?;
                    actions::out(add(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_team",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a sales team's name, leader or archive it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TeamChange = wire::read(input)?;
                    actions::out(update(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.set_team_members",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a sales team's members",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TeamMembers = wire::read(input)?;
                    actions::out(set_members(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.assign_team",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a sales team on a quote, an order, a lead or a deal, or clear it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: AssignTeam = wire::read(input)?;
                    actions::out(assign(ctx.handle(), input).await?)
                })
            },
        },
    ]
}
