use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity::{self, Role};
use crate::registry::SubjectDef;

use super::shared::{ById, guard_passkey_authority, out, read};

/// What the chain looks up the account by (spec 149). The id is in what the
/// caller sent; before and after are the list or the delegation, so an
/// address is not in the entry.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "identity.give",
        kind: "app_user",
        id: "id",
    },
    SubjectDef {
        action: "identity.take",
        kind: "app_user",
        id: "id",
    },
    SubjectDef {
        action: "identity.delegate",
        kind: "app_user",
        id: "id",
    },
    SubjectDef {
        action: "identity.recall",
        kind: "app_user",
        id: "id",
    },
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnePermission {
    id: String,
    permission: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DelegateTo {
    id: String,
    /// A moment. The screen's date-and-time box sends `2026-10-09T14:30`,
    /// read in the workspace's timezone; the API sends an instant with its
    /// offset (`clock::instant`). Empty is none.
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    date: Option<String>,
}

/// Only an owner, and not one who is acting under a delegation (spec 149).
/// The delegation refusal comes first, so a holder meets it even on their
/// own account.
fn only_an_owner_grants(ctx: &Ctx) -> Result<()> {
    if ctx.principal().delegation.is_some() {
        return Err(AppError::new("identity.delegation_cannot_grant"));
    }
    if ctx.role() != Role::Owner {
        return Err(AppError::new("identity.only_the_owner_grants"));
    }
    Ok(())
}

/// The account a grant may name: not the caller's, and not an owner's.
async fn account_for_a_grant(ctx: &Ctx, id: &str) -> Result<identity::User> {
    only_an_owner_grants(ctx)?;
    let user = identity::get_by_id(ctx.handle(), id).await?;
    if user.id == ctx.principal().user {
        return Err(AppError::new("identity.grant_not_your_own").on_field("id"));
    }
    if user.role()? == Role::Owner {
        return Err(AppError::new("identity.grant_above_owner").on_field("id"));
    }
    Ok(user)
}

/// A permission the table will not store, and an owner is refused or that
/// is the workspace itself (spec 149). `.public` is the table's third
/// spelling, beside `.guest` and `.portal`.
fn above_an_owner(permission: &str) -> bool {
    permission.ends_with(".guest")
        || permission.ends_with(".portal")
        || permission.ends_with(".public")
        || matches!(
            permission,
            "identity.admin" | "tenant.admin" | "entitlement.admin"
        )
}

fn the_list(user: &identity::User) -> Vec<String> {
    user.added.clone().unwrap_or_default()
}

fn check_grant(user: &identity::User, permission: &str) -> Result<()> {
    if permission.is_empty() {
        return Err(AppError::new("identity.no_such_permission").on_field("permission"));
    }
    if above_an_owner(permission) {
        return Err(AppError::new("identity.grant_above_owner").on_field("permission"));
    }
    if permission.starts_with("platform.") {
        return Err(AppError::new("identity.grant_not_platform").on_field("permission"));
    }
    if !permission_is_known(permission) {
        return Err(AppError::new("identity.no_such_permission").on_field("permission"));
    }
    if crate::permission::allows(user.role()?, permission) {
        return Err(AppError::new("identity.grant_already_the_role").on_field("permission"));
    }
    let added = the_list(user);
    if added.iter().any(|one| one == permission) {
        return Err(AppError::new("identity.grant_already").on_field("permission"));
    }
    Ok(())
}

/// Add one permission. A refusal writes nothing and leaves the list as it was.
pub async fn give(ctx: Ctx, input: serde_json::Value) -> Result<serde_json::Value> {
    let args: OnePermission = read(input)?;
    let user = account_for_a_grant(&ctx, &args.id).await?;
    let permission = args.permission.trim();
    check_grant(&user, permission)?;
    let mut added = the_list(&user);
    ctx.remember(&serde_json::json!({ "added": added }));
    added.push(permission.to_string());
    let stored = identity::add_permission(ctx.handle(), &user.id, added).await?;
    out(&serde_json::json!({ "added": the_list(&stored) }))
}

/// Take one permission off the list. One that is not there writes nothing.
pub async fn take(ctx: Ctx, input: serde_json::Value) -> Result<serde_json::Value> {
    let args: OnePermission = read(input)?;
    let user = account_for_a_grant(&ctx, &args.id).await?;
    let permission = args.permission.trim();
    let added = the_list(&user);
    if !added.iter().any(|one| one == permission) {
        return Err(AppError::new("identity.grant_absent").on_field("permission"));
    }
    ctx.remember(&serde_json::json!({ "added": added }));
    let added: Vec<String> = added.into_iter().filter(|one| one != permission).collect();
    let stored = identity::store_added(ctx.handle(), &user.id, added).await?;
    out(&serde_json::json!({ "added": the_list(&stored) }))
}

/// What a screen says about a delegation (spec 149).
///
/// A date chosen on the screen is stored as the next local midnight, and
/// shown as that date: the day it still holds through. Any other moment is
/// shown as that moment, where the workspace is.
enum DelegationLine {
    Open,
    Date(String),
    Time(String),
}

fn delegation_line(until: Option<DateTime<Utc>>, timezone: &str) -> DelegationLine {
    let Some(until) = until else {
        return DelegationLine::Open;
    };
    let local = crate::clock::LocalDay::of(until, timezone);
    if until == local.starts_at() {
        let date = local.date.pred_opt().unwrap_or(local.date);
        DelegationLine::Date(date.to_string())
    } else {
        DelegationLine::Time(crate::clock::stamp(until, timezone))
    }
}

/// The end a delegation is given: a moment, that day's end, or none.
fn the_end(
    ctx: &Ctx,
    until: Option<String>,
    date: Option<String>,
) -> Result<Option<DateTime<Utc>>> {
    let tidy = |text: Option<String>| {
        text.map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    };
    let date = tidy(date);
    match (tidy(until), date) {
        (Some(_), Some(_)) => Err(AppError::new("action.bad_input")),
        (Some(text), None) => {
            let moment = crate::clock::instant(&text, ctx.timezone())
                .ok_or_else(|| AppError::new("action.bad_input").on_field("until"))?;
            Ok(Some(moment))
        }
        (None, Some(text)) => {
            let date = NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                .map_err(|_| AppError::new("action.bad_input").on_field("date"))?;
            let day = crate::clock::LocalDay {
                date,
                timezone: ctx.timezone().to_string(),
            };
            Ok(Some(day.ends_at()))
        }
        (None, None) => Ok(None),
    }
}

/// Give a delegation, or replace the one a manager holds. The same value
/// again writes nothing.
pub async fn delegate(ctx: Ctx, input: serde_json::Value) -> Result<serde_json::Value> {
    let args: DelegateTo = read(input)?;
    let user = account_for_a_grant(&ctx, &args.id).await?;
    if user.role()? != Role::Manager {
        return Err(AppError::new("identity.delegation_not_a_manager").on_field("id"));
    }
    let until = the_end(&ctx, args.until, args.date)?;
    if let Some(end) = until
        && end <= ctx.now()
    {
        return Err(AppError::new("identity.delegation_not_ahead").on_field("until"));
    }
    let next = identity::Delegation {
        owner: ctx.principal().user.clone(),
        until,
    };
    if user.delegation.as_ref() == Some(&next) {
        return Ok(crate::registry::unchanged(
            serde_json::json!({ "id": user.id }),
        ));
    }
    if let Some(before) = &user.delegation {
        ctx.remember(before);
    }
    identity::store_delegation(ctx.handle(), &user.id, Some(next.clone())).await?;
    out(&next)
}

/// Take a delegation back. An account that holds none writes nothing.
pub async fn recall(ctx: Ctx, input: serde_json::Value) -> Result<serde_json::Value> {
    let args: ById = read(input)?;
    only_an_owner_grants(&ctx)?;
    if args.id == ctx.principal().user {
        return Err(AppError::new("identity.grant_not_your_own").on_field("id"));
    }
    let user = identity::get_by_id(ctx.handle(), &args.id).await?;
    let Some(before) = user.delegation.clone() else {
        return Err(AppError::new("identity.delegation_absent"));
    };
    ctx.remember(&before);
    identity::store_delegation(ctx.handle(), &user.id, None).await?;
    Ok(serde_json::Value::Null)
}

/// Whether some action declares this permission. Inside a call, that is the
/// registry that is running. Outside one, the platform's own actions.
fn permission_is_known(permission: &str) -> bool {
    match crate::registry::permission_is_declared(permission) {
        Some(found) => found,
        None => super::definitions()
            .iter()
            .any(|def| def.permission == permission),
    }
}

/// The person's screen (spec 149): whether an owner may grant, and the one
/// line that says a delegation holds and until when.
pub(super) fn person_for_the_screen(
    ctx: &Ctx,
    person: &identity::User,
    second_step: bool,
    last_owner: bool,
) -> Result<serde_json::Value> {
    let mut shown =
        serde_json::to_value(person).map_err(|_| AppError::internal("action.bad_output"))?;
    let holds = person
        .delegation
        .as_ref()
        .filter(|one| identity::still_holds(one, ctx.now()));
    let owner_grants = ctx.role() == Role::Owner && ctx.principal().delegation.is_none();
    let role = person.role().ok();
    let may_grant = owner_grants && role == Some(Role::Manager);
    if crate::permission::allows_for(ctx.principal(), "identity.write")
        && super::shared::guard_authority(ctx, person, None).is_ok()
    {
        let roles: Vec<_> = Role::ALL
            .into_iter()
            .filter(|role| super::shared::guard_authority(ctx, person, Some(*role)).is_ok())
            // Somebody has to own the workspace: the last owner stays one.
            .filter(|role| !last_owner || *role == Role::Owner)
            .map(Role::as_str)
            .collect();
        shown["roles"] = serde_json::json!(roles);
    }
    shown["mayGrant"] = serde_json::Value::Bool(may_grant);
    shown["mayRecall"] = serde_json::Value::Bool(may_grant && holds.is_some());
    shown["mayAdd"] = serde_json::Value::Bool(
        owner_grants && person.id != ctx.principal().user && role != Some(Role::Owner),
    );
    if shown["mayAdd"] == true {
        let mut options = crate::registry::declared_permissions();
        options.sort_unstable();
        options.dedup();
        options.retain(|permission| check_grant(person, permission).is_ok());
        shown["grantable"] = serde_json::json!(options);
    }
    let added = person.added.clone().unwrap_or_default();
    shown["hasAdded"] = serde_json::Value::Bool(!added.is_empty());
    shown["addedRows"] = serde_json::Value::Array(
        added
            .into_iter()
            .map(|permission| serde_json::json!({ "permission": permission }))
            .collect(),
    );
    if let Some(one) = holds {
        match delegation_line(one.until, ctx.timezone()) {
            DelegationLine::Open => shown["delegationOpen"] = serde_json::Value::Bool(true),
            DelegationLine::Date(date) => {
                shown["delegationDate"] = serde_json::Value::String(date);
            }
            DelegationLine::Time(when) => {
                shown["delegationWhen"] = serde_json::Value::String(when);
            }
        }
    }
    shown["secondStep"] = serde_json::Value::Bool(second_step);
    shown["mayManagePasskeys"] = serde_json::Value::Bool(
        matches!(ctx.role(), Role::Owner | Role::Manager)
            && guard_passkey_authority(ctx, person).is_ok(),
    );
    Ok(shown)
}

/// The people list's column (spec 149): the same line, or nothing.
pub(super) fn note_delegation(row: &mut serde_json::Value, timezone: &str, now: DateTime<Utc>) {
    let Some(delegation) = row.get("delegation").filter(|value| value.is_object()) else {
        return;
    };
    let until = match delegation.get("until").and_then(|value| value.as_str()) {
        Some(text) => match DateTime::parse_from_rfc3339(text) {
            Ok(at) => Some(at.with_timezone(&Utc)),
            Err(_) => return,
        },
        None => None,
    };
    if !identity::still_holds(
        &identity::Delegation {
            owner: String::new(),
            until,
        },
        now,
    ) {
        return;
    }
    let (kind, params) = match delegation_line(until, timezone) {
        DelegationLine::Open => ("identity.text.delegation_no_end", None),
        DelegationLine::Date(date) => (
            "identity.text.delegation_until_date",
            Some(serde_json::json!({ "date": date })),
        ),
        DelegationLine::Time(when) => (
            "identity.text.delegation_until_time",
            Some(serde_json::json!({ "when": when })),
        ),
    };
    row["delegationKind"] = serde_json::Value::String(kind.to_string());
    if let Some(params) = params {
        row["delegationParams"] = params;
    }
}
