//! Who may sign which kind with which meaning (spec 098, decision 3).
//!
//! A row names a role or a person. A signature that matches neither is
//! refused, and that refusal does not count as a wrong password.

use std::str::FromStr;

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, Role};
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::model::{Filter, Grant, Right};

const FIELDS: &str = "record::id(id) AS id, document_kind, meaning, holder, role, person";

fn present(value: &Option<String>) -> Option<String> {
    value
        .as_ref()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn role_holder(role: Role) -> String {
    format!("role:{}", role.as_str())
}

fn user_holder(user: &str) -> String {
    format!("user:{user}")
}

async fn holders(ctx: &Ctx) -> Result<Vec<String>> {
    let user = identity::get_by_id(ctx.handle(), ctx.actor()).await?;
    Ok(vec![role_holder(user.role()?), user_holder(ctx.actor())])
}

/// Only this caller's choices. Signing still checks the current grant.
pub async fn mine(ctx: &Ctx) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT document_kind, meaning FROM signing_right WHERE holder IN $holders")
        .bind(("holders", holders(ctx).await?))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let mut choices = serde_json::json!({"any": !rows.is_empty()});
    for row in rows {
        if let (Some(kind), Some(meaning)) =
            (row["document_kind"].as_str(), row["meaning"].as_str())
        {
            choices[kind][meaning] = true.into();
        }
    }
    Ok(choices)
}

/// Whether the signed-in person may sign this kind with this meaning.
/// The role is matched exactly: a grant to a manager is not a grant to
/// an owner, and a grant to staff is not a grant to everyone above them.
pub async fn permits(ctx: &Ctx, kind: &str, meaning: &str) -> Result<bool> {
    let holders = holders(ctx).await?;
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM signing_right
             WHERE document_kind = $kind AND meaning = $meaning AND holder IN $holders
             ORDER BY id LIMIT 1",
        )
        .bind(("kind", kind.to_string()))
        .bind(("meaning", meaning.to_string()))
        .bind(("holders", holders))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(!ids.is_empty())
}

/// Grant a role or a person the right to sign one kind with one meaning.
pub async fn grant(ctx: &Ctx, input: Grant) -> Result<Right> {
    let kind = crate::signing::kind_of(&input.document_kind)?;
    let meaning = crate::signing::meaning_of(&input.meaning)?;
    let role = present(&input.role);
    let user = present(&input.user);
    let (holder, role, person) = match (role, user) {
        (Some(role), None) => {
            let role = Role::from_str(&role)?;
            (role_holder(role), Some(role.as_str().to_string()), None)
        }
        (None, Some(user)) => {
            let user = identity::get_by_id(ctx.handle(), &user).await?;
            (user_holder(&user.id), None, Some(user.id))
        }
        _ => return Err(AppError::new("esign.one_holder")),
    };
    if let Some(existing) = find_holder(ctx, kind, meaning, &holder).await? {
        return Err(AppError::conflict("esign.right_exists").with("id", existing));
    }
    let id = xlarge_platform::ids::new_id();
    let written = match &person {
        Some(person) => {
            ctx.handle()
                .guarded(
                    "CREATE type::record('signing_right', $id) SET
                         document_kind = $kind, meaning = $meaning, holder = $holder,
                         role = NONE, person = $person;",
                )
                .bind("id", &id)
                .bind("kind", kind)
                .bind("meaning", meaning)
                .bind("holder", &holder)
                .bind("person", person)
                .run()
                .await
        }
        None => {
            ctx.handle()
                .guarded(
                    "CREATE type::record('signing_right', $id) SET
                         document_kind = $kind, meaning = $meaning, holder = $holder,
                         role = $role, person = NONE;",
                )
                .bind("id", &id)
                .bind("kind", kind)
                .bind("meaning", meaning)
                .bind("holder", &holder)
                .bind("role", role.clone().unwrap_or_default())
                .run()
                .await
        }
    };
    if let Err(err) = written {
        if err.code == "db.duplicate" {
            return Err(AppError::conflict("esign.right_exists"));
        }
        return Err(err);
    }
    get(ctx, &id).await
}

/// Take a grant away. The signatures already made stay.
pub async fn revoke(ctx: &Ctx, id: &str) -> Result<Right> {
    let row = get(ctx, id).await?;
    ctx.handle()
        .guarded("DELETE type::record('signing_right', $id)")
        .bind("id", id.trim())
        .run()
        .await?;
    Ok(row)
}

pub async fn rights(ctx: &Ctx, filter: Filter) -> Result<Listing<Right>> {
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query,
    };
    let binds = page.query_binds();
    let mut conditions: Vec<&str> = Vec::new();
    if page.searched().is_some() {
        conditions.push("fn::fold_key(holder) CONTAINS fn::fold_key($query)");
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "signing_right",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Right| Cursor::by_id(row.id.clone()),
    )
    .await
}

async fn find_holder(ctx: &Ctx, kind: &str, meaning: &str, holder: &str) -> Result<Option<String>> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM signing_right
             WHERE document_kind = $kind AND meaning = $meaning AND holder = $holder
             ORDER BY id LIMIT 1",
        )
        .bind(("kind", kind.to_string()))
        .bind(("meaning", meaning.to_string()))
        .bind(("holder", holder.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(ids.into_iter().next())
}

async fn get(ctx: &Ctx, id: &str) -> Result<Right> {
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('signing_right', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Right> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("esign.no_such_right").with("id", id))
}
