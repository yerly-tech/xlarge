//! A member asks a manager to turn a module on (spec 178).
//!
//! The ask does not turn the module on. Each active owner and each active
//! manager gets a to-do for it. Granting calls the host's turn-on (ADR 0050),
//! which sows the module's tables; when the host has not said how, the grant
//! is the entitlement alone. Refusing leaves the module off. Either way the
//! asker is told.

use std::sync::{Arc, OnceLock};

use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::page::{Listing, Page};
use crate::registry::{ActionDef, ActionKind};

/// What turns a module on. The platform does not sow another module's tables.
pub type TurnOn = Arc<dyn Fn(Ctx, String) -> BoxFuture<'static, Result<()>> + Send + Sync>;

static TURN_ON: OnceLock<TurnOn> = OnceLock::new();

const ASK: &str = "install.own";
const DECIDE: &str = "install.admin";

const FIELDS: &str = "record::id(id) AS id, module, record::id(asked_by) AS asked_by, state, \
     IF decided_by = NONE THEN NONE ELSE record::id(decided_by) END AS decided_by, decided_at";

/// Say, once, how a granted request turns its module on. A second call is ignored.
pub fn turn_on_with(turn: TurnOn) {
    let _ = TURN_ON.set(turn);
}

/// Whether the host has said how a granted request turns a module on.
pub fn turn_on_is_wired() -> bool {
    TURN_ON.get().is_some()
}

/// One request, as a screen shows it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub module: String,
    pub asked_by: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<DateTime<Utc>>,
}

/// What asking sends: the module's key, nothing else.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ask {
    pub module: String,
}

/// Granting or refusing the request the screen was opened on.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decide {
    pub id: String,
}

/// A module key a manager can be asked to turn on: a short name, not one of
/// the platform's own.
fn module_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    let ok = (1..=40).contains(&name.len())
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase())
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_');
    if !ok || crate::entitlement::is_platform(name) {
        return Err(AppError::new("install.not_a_module").on_field("module"));
    }
    Ok(name.to_string())
}

fn request_id(raw: &str) -> Result<String> {
    let id = raw.trim();
    if (1..=40).contains(&id.len()) && id.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        Ok(id.to_string())
    } else {
        Err(AppError::not_found("install.no_such"))
    }
}

fn may_decide(ctx: &Ctx) -> Result<()> {
    if crate::permission::allows(ctx.role(), DECIDE) {
        Ok(())
    } else {
        Err(AppError::forbidden("install.not_a_manager"))
    }
}

async fn managers(ctx: &Ctx) -> Result<Vec<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM app_user
             WHERE role IN ['owner', 'manager'] AND state = 'active'",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn open_for(ctx: &Ctx, module: &str) -> Result<bool> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE id FROM install_request
             WHERE module = $module AND state = 'open' ORDER BY id LIMIT 1",
        )
        .bind(("module", module.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// Ask a manager to turn a module on. The module stays off.
pub async fn ask(ctx: &Ctx, input: Ask) -> Result<Request> {
    let module = module_name(&input.module)?;
    crate::entitlement::offered(&module)?;
    let live = crate::entitlement::live(ctx.db(), ctx.tenant().as_str()).await?;
    if live.contains(&module) {
        return Err(AppError::conflict("install.already_on").on_field("module"));
    }
    if open_for(ctx, &module).await? {
        return Err(AppError::conflict("install.already_asked").on_field("module"));
    }
    let managers = managers(ctx).await?;
    if managers.is_empty() {
        return Err(AppError::new("install.no_manager"));
    }
    let id = crate::ids::new_id();
    let asker = ctx.actor().to_string();
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('install_request', $id) SET
                 module = $module, asked_by = type::record('app_user', $asker), state = 'open'",
        )
        .bind(("id", id.clone()))
        .bind(("module", module.clone()))
        .bind(("asker", asker))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let summary = crate::i18n::say(
        ctx.language(),
        "install.activity.ask",
        &[("module", module.as_str())],
    );
    let due = ctx.today().date.to_string();
    for manager in managers {
        crate::activities::schedule(
            ctx,
            crate::activities::Schedule {
                type_code: "todo".into(),
                summary: summary.clone(),
                note: None,
                due_on: Some(due.clone()),
                assignee: Some(manager),
                record_table: Some("install_request".into()),
                record_id: Some(id.clone()),
            },
        )
        .await?;
    }
    one(ctx, &id).await
}

/// One request. Missing is `install.no_such`.
pub async fn one(ctx: &Ctx, id: &str) -> Result<Request> {
    let id = request_id(id)?;
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('install_request', $id)"
        ))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let row: Option<Request> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("install.no_such"))
}

/// Requests still waiting for an answer.
pub async fn open(ctx: &Ctx, page: &Page) -> Result<Listing<Request>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM install_request WHERE state = 'open' ORDER BY id"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Request> = response.take(0).map_err(AppError::from)?;
    Ok(Listing::of_all(rows, page))
}

/// The requests this person asked for.
pub async fn mine(ctx: &Ctx, page: &Page) -> Result<Listing<Request>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM install_request \
             WHERE record::id(asked_by) = $user ORDER BY id"
        ))
        .bind(("user", ctx.actor().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Request> = response.take(0).map_err(AppError::from)?;
    Ok(Listing::of_all(rows, page))
}

async fn switched(ctx: &Ctx, module: &str) -> Result<()> {
    if let Some(turn) = TURN_ON.get() {
        return turn(ctx.clone(), module.to_string()).await;
    }
    crate::entitlement::grant_in(
        &ctx.platform().await?,
        ctx.tenant().as_str(),
        module,
        Some("asked".to_string()),
        None,
    )
    .await
    .map(|_| ())
}

async fn settle(
    ctx: &Ctx,
    id: &str,
    state: &str,
    told: &str,
    feedback_code: &str,
) -> Result<Request> {
    may_decide(ctx)?;
    let id = request_id(id)?;
    let current = one(ctx, &id).await?;
    if current.state != "open" {
        return Err(AppError::conflict("install.already_decided"));
    }
    if state == "granted" {
        switched(ctx, &current.module).await?;
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "UPDATE type::record('install_request', $id) SET
                 state = $state,
                 decided_by = type::record('app_user', $by),
                 decided_at = $at
             WHERE state = 'open'
             RETURN record::id(id) AS id",
        )
        .bind(("id", id.clone()))
        .bind(("state", state.to_string()))
        .bind(("by", ctx.actor().to_string()))
        .bind(("at", ctx.now()))
        .await
        .map_err(AppError::from)?;
    let wrote: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if wrote.is_empty() {
        return Err(AppError::conflict("install.already_decided"));
    }
    let feedback = crate::i18n::say(ctx.language(), feedback_code, &[]);
    ctx.handle()
        .conn()
        .query(
            "UPDATE activity SET
                 done = true, done_at = $at, feedback = $feedback, version = version + 1
             WHERE record_table = 'install_request' AND record_id = $id AND done = false",
        )
        .bind(("at", ctx.now()))
        .bind(("feedback", feedback))
        .bind(("id", id.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    crate::notify::raise(
        ctx.handle(),
        crate::notify::Message::to(crate::notify::To::Person(current.asked_by.clone()), told)
            .with(serde_json::json!({ "module": current.module }))
            .sent_by(ctx.actor())
            .once_about(told, id.clone())
            .pointing_at("screen:install.ask"),
    )
    .await?;
    one(ctx, &id).await
}

/// Turn the module on and tell the person who asked.
pub async fn grant(ctx: &Ctx, input: Decide) -> Result<Request> {
    settle(
        ctx,
        &input.id,
        "granted",
        "install.told.granted",
        "install.activity.granted",
    )
    .await
}

/// Leave the module off and tell the person who asked.
pub async fn refuse(ctx: &Ctx, input: Decide) -> Result<Request> {
    settle(
        ctx,
        &input.id,
        "refused",
        "install.told.refused",
        "install.activity.refused",
    )
    .await
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The actions a workspace can call.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "install.ask",
            permission: ASK,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask a manager to turn a module on; the ask does not turn it on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Ask = crate::wire::read(input)?;
                    out(&ask(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "install.grant",
            permission: DECIDE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Grant a request and turn the module on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Decide = crate::wire::read(input)?;
                    out(&grant(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "install.refuse",
            permission: DECIDE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Refuse a request; the module stays off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Decide = crate::wire::read(input)?;
                    out(&refuse(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "install.open",
            permission: DECIDE,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Module requests still waiting for an answer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = crate::wire::read(input)?;
                    crate::page::answer(open(&ctx, &page).await?).await
                })
            },
        },
        ActionDef {
            name: "install.one",
            permission: DECIDE,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One request to turn a module on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id = input
                        .get("id")
                        .and_then(|value| value.as_str())
                        .unwrap_or("");
                    out(&one(&ctx, id).await?)
                })
            },
        },
        ActionDef {
            name: "install.mine",
            permission: ASK,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The module requests the person asking made",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = crate::wire::read(input)?;
                    crate::page::answer(mine(&ctx, &page).await?).await
                })
            },
        },
    ]
}
