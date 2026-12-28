//! API keys (spec 023): a key acts as one person, with the role they hold at
//! each use and nothing more.
//!
//! The whole key — `xl_`, the key's id, `_`, 32 random bytes in hex — is
//! shown once, in the answer that made it, and kept only as a SHA-256 digest,
//! compared in constant time. It may carry a last day, is revoked at once, and
//! stops with a person who can no longer sign in. What it writes is in the
//! chain as that person, of the kind `key:<its name>`, never its secret; an
//! approval, which needs a person at a keyboard, refuses it.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::{Principal, UserState};
use crate::page::{Cursor, Listing, Page};
use crate::registry::{ActionDef, ActionKind};
use crate::wire::read;

/// What every key begins with, so one found in a log or a repository is
/// recognised for what it is.
pub const PREFIX: &str = "xl_";

/// The kind a key's principal carries: `key:` and the key's name.
pub const KIND: &str = "key:";

/// Whether a key still opens anything: not revoked, not past its last day, and
/// not one somebody who is no owner made for an owner.
macro_rules! is_live {
    () => {
        "(revoked_at = NONE AND (expires_at = NONE OR expires_at > time::now())
          AND (user.role != 'owner' OR created_by = user OR created_by.role = NONE
               OR created_by.role = 'owner'))"
    };
}
pub(crate) use is_live;

const FIELDS: &str = concat!(
    "record::id(id) AS id, name, record::id(user) AS user, user.email AS person, \
     expires_on, IF revoked_at = NONE THEN NONE ELSE <string> revoked_at END AS revoked_at, \
     IF last_used_at = NONE THEN NONE ELSE <string> last_used_at END AS last_used_at, \
     <string> created_at AS created_at, ",
    is_live!(),
    " AS live"
);

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Key {
    pub id: String,
    pub name: String,
    pub user: String,
    /// The person it acts as, by their address.
    pub person: Option<String>,
    /// Its last day, in the workspace's time; none for a key that does not run
    /// out.
    pub expires_on: Option<String>,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
    pub created_at: String,
    /// Neither revoked nor past its last day.
    pub live: bool,
}

/// A key just made, and its secret, shown this once.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    #[serde(flatten)]
    pub key: Key,
    pub secret: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewKey {
    pub name: String,
    /// The person it acts as, by their address.
    pub person: String,
    pub expires_on: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ById {
    id: String,
}

fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub async fn get(handle: &Handle, id: &str) -> Result<Key> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('api_key', $id)"))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Key> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("apikeys.no_such_key").on_field("id"))
}

/// A page of keys, newest first, by name.
pub async fn list(handle: &Handle, page: Page) -> Result<Listing<Key>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    let binds = page.query_binds();
    crate::page::read(
        handle,
        crate::page::Source {
            table: "api_key",
            fields: FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Key| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// Whose key somebody may make: their own, or, as an owner, anybody's below
/// one. A key signs in as its person, so somebody an owner's authority is lent
/// to makes one for whom they may let in, and never for an owner: it would
/// speak as the owner after the authority was taken back.
fn guard_whose(ctx: &Ctx, person: &crate::identity::User) -> Result<()> {
    if person.id == ctx.principal().user {
        return Ok(());
    }
    crate::actions::guard_way_in(ctx, person)?;
    if person.role()? == crate::identity::Role::Owner {
        return Err(AppError::forbidden("action.not_allowed")
            .with("because", "an owner's key is made by that owner alone")
            .on_field("person"));
    }
    Ok(())
}

/// A key for a person who may sign in; its secret is in the answer, once.
pub async fn add(ctx: &Ctx, input: NewKey) -> Result<Made> {
    let handle = ctx.handle();
    if ctx.principal().kind.starts_with(KIND) {
        // A key does not make keys: one leaked key would otherwise be as many
        // as its finder liked, each outliving the revocation of the first.
        return Err(AppError::forbidden("apikeys.not_with_a_key"));
    }
    let name =
        tidy(Some(input.name)).ok_or_else(|| AppError::new("field.required").on_field("name"))?;
    let person = crate::identity::get_user(handle, input.person.trim())
        .await
        .map_err(|_| AppError::not_found("apikeys.no_such_person").on_field("person"))?;
    if matches!(person.state()?, UserState::Disabled | UserState::Deleted) {
        return Err(AppError::new("apikeys.person_disabled").on_field("person"));
    }
    guard_whose(ctx, &person)?;
    let (expires_on, expires_at) = match tidy(input.expires_on) {
        Some(day) => {
            let date = chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
                .map_err(|_| AppError::new("apikeys.bad_day").on_field("expiresOn"))?;
            if date < ctx.today().date {
                return Err(AppError::new("apikeys.day_gone_by").on_field("expiresOn"));
            }
            let last = crate::clock::LocalDay {
                date,
                timezone: ctx.timezone().to_string(),
            };
            (Some(day), Some(last.ends_at()))
        }
        None => (None, None),
    };
    let id = crate::ids::new_id();
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the operating system has a random source");
    let secret = format!("{PREFIX}{id}_{}", hex::encode(bytes));
    let by = ctx.principal().user.clone();
    // One's own key, made where somebody else may be signed in, is theirs too:
    // it counts as made by them.
    let (mark, from) = match ctx.principal().session.as_deref() {
        Some(session) if person.id == by => (
            crate::identity::who_else_knows!(),
            crate::identity::made_in(session),
        ),
        _ => ("LET $mark = NONE;", serde_json::Value::Null),
    };
    handle
        .guarded(format!(
            "{mark}
             CREATE type::record('api_key', $id) SET name = $name,
                 user = type::record('app_user', $user), secret_hash = $hash,
                 expires_on = $expires_on ?? NONE,
                 expires_at = IF ($expires_at ?? NONE) = NONE THEN NONE
                              ELSE <datetime> $expires_at END,
                 created_by = type::record('app_user',
                     IF $mark = NONE THEN $by ELSE string::slice($mark, 6) END);"
        ))
        .bind("from", from)
        .bind("id", id.clone())
        .bind("name", name)
        .bind("user", person.id)
        .bind("hash", crate::identity::digest_of(&secret))
        .bind("expires_on", expires_on)
        .bind("expires_at", expires_at)
        .bind("by", by)
        .run()
        .await?;
    Ok(Made {
        key: get(handle, &id).await?,
        secret,
    })
}

/// Revoked at once; a revoked key stays revoked.
pub async fn revoke(ctx: &Ctx, id: &str) -> Result<Key> {
    let handle = ctx.handle();
    let found = get(handle, id).await?;
    if found.revoked_at.is_some() {
        return Err(AppError::new("apikeys.already_revoked").on_field("id"));
    }
    handle
        .guarded("UPDATE type::record('api_key', $id) SET revoked_at = time::now();")
        .bind("id", found.id.clone())
        .run()
        .await?;
    get(handle, &found.id).await
}

/// The person a key acts as, read now: their role as it is at this request,
/// and nobody at all once they are disabled or gone.
pub async fn authenticate(handle: &Handle, raw: &str) -> Result<Principal> {
    let refused = || AppError::unauthorized("identity.no_session");
    let rest = raw.strip_prefix(PREFIX).ok_or_else(refused)?;
    let (id, _) = rest.split_once('_').ok_or_else(refused)?;
    #[derive(Deserialize, SurrealValue)]
    struct Found {
        name: String,
        user: String,
        secret_hash: String,
        live: bool,
    }
    let mut response = handle
        .conn()
        .query(concat!(
            "SELECT name, record::id(user) AS user, secret_hash, ",
            is_live!(),
            " AS live FROM type::record('api_key', $id)",
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Found> = response.take(0).map_err(AppError::from)?;
    let found = found.ok_or_else(refused)?;
    if !crate::egress::same(
        crate::identity::digest_of(raw).as_bytes(),
        found.secret_hash.as_bytes(),
    ) {
        return Err(refused());
    }
    if !found.live {
        return Err(AppError::unauthorized("apikeys.not_live"));
    }
    // A person deleted is nobody, and their key with them.
    let user = crate::identity::get_by_id(handle, &found.user)
        .await
        .map_err(|_| refused())?;
    match user.state()? {
        UserState::Disabled => return Err(AppError::unauthorized("identity.disabled")),
        UserState::Deleted => return Err(refused()),
        UserState::Invited | UserState::Active => {}
    }
    // When it was last used, at most once in ten minutes; never failing the
    // request it belongs to.
    let touch = handle
        .conn()
        .query(
            "UPDATE type::record('api_key', $id) SET last_used_at = time::now()
             WHERE revoked_at = NONE
               AND (last_used_at = NONE OR last_used_at < time::now() - 10m)",
        )
        .bind(("id", id.to_string()))
        .await
        .and_then(|response| response.check());
    if let Err(err) = touch {
        tracing::warn!(
            kind = err.kind_str(),
            code = %crate::error::map_database_error(&err).code,
            "could not record when a key was last used"
        );
    }
    let user = crate::identity::lapse_if_due(handle, user).await?;
    let (added, delegation) = crate::identity::carried(&user);
    Ok(Principal {
        user: user.id,
        email: user.email,
        role: user.role.parse()?,
        session: Some(format!("{KIND}{id}")),
        kind: format!("{KIND}{}", found.name),
        portal: None,
        guest: None,
        lendings: Vec::new(),
        connector: None,
        modules: user.modules,
        added,
        delegation,
        view_only: false,
        script_grants: None,
    })
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "apikeys.keys",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's API keys: whose, until when, and whether still live",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&list(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "apikeys.add",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An API key acting as one person; its secret is shown once",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { out(&add(&ctx, read(input)?).await?) }),
        },
        ActionDef {
            name: "apikeys.revoke",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An API key revoked at once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&revoke(&ctx, &at.id).await?)
                })
            },
        },
    ]
}
