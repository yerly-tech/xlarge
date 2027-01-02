//! A gated action an agent asked for, waiting for a person (spec 211 §3).
//!
//! An agent never runs a money, legal or outgoing action, nor one that asks to
//! be confirmed, with a lending or without one. Its call is kept as a **proposal** instead:
//! the action, what it would be called with, the agent's one-line reason, and
//! whose agent asked. Nothing of the action runs. A person who holds the
//! action's own permission approves it from their own session, with the
//! second step the action would ask for when run directly, and the registry
//! then runs it as **the approver** (`Registry::call`, after [`APPROVE`]
//! answers). Or a person rejects it, and nothing runs. A proposal nobody
//! decided in [`DAYS`] days expires: a send or a payment approved late is a
//! wrong send or payment (spec 211, question 7).
//!
//! The shape is spec 134's `approval_request` (an action and its input, a
//! state decided once, who decided, and what the run said in `ran`), but not
//! its table: there the asker may never decide and the deciders are named by
//! role and step, while here the person the agent acts for may approve their
//! own agent's proposal, and so may anyone with the action's permission
//! (question 2). The rules the database can hold are in
//! `schema/tenant.surql` (`proposal`), not here.
//!
//! The chain holds two entries for one proposal, linked by id: the proposal's
//! own (the gated action's name, the agent with its lending and connector,
//! about `proposal:<id>`), and the decision's (`agents.proposal_approve` or
//! `agents.proposal_reject`, the approver, about the same proposal, its answer
//! naming the proposal's entry and the proposer). An expiry is the machine's
//! entry (`agents.proposal_expired`).

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::registry::{ActionDef, ActionKind};

/// How long a proposal waits for a person (spec 211, question 7).
pub const DAYS: i64 = 7;

/// The argument an agent says why in. Taken out of the input before the
/// proposal keeps it, so the action is later called with what it takes.
pub const REASON: &str = "agentReason";

/// The longest reason kept. One line; the schema says so too.
pub const REASON_LONGEST: usize = 300;

/// A person approves a proposal, and the registry runs it as them.
pub const APPROVE: &str = "agents.proposal_approve";
/// A person rejects a proposal, and nothing runs.
pub const REJECT: &str = "agents.proposal_reject";
/// The proposals waiting that this person could decide.
pub const WAITING: &str = "agents.proposals";
/// The machine's entry when a proposal is found past its days.
pub const EXPIRED: &str = "agents.proposal_expired";

/// The kind a chain entry names a proposal by.
const SUBJECT: &str = "proposal";

/// One proposal as it is kept.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
pub struct Proposal {
    pub id: String,
    pub action: String,
    pub permission: String,
    pub gate: String,
    pub input: Value,
    pub reason: String,
    pub proposed_by: String,
    pub lending: Option<String>,
    pub connector: Option<String>,
    pub workspace: String,
    pub company: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub state: String,
    pub decided_by: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub entry: Option<i64>,
    pub ran: Option<String>,
    /// Who asked for the write this was proposed from inside of, when there
    /// was one: an agent carrying on somebody else's import.
    pub asked_before: Vec<String>,
    #[serde(skip)]
    pub(crate) participants: Vec<String>,
}

impl Proposal {
    /// Everybody who had a hand in asking, the first to ask first.
    pub(crate) fn askers(&self) -> Vec<String> {
        let mut askers = self.asked_before.clone();
        askers.push(self.proposed_by.clone());
        askers
    }
}

const FIELDS: &str = "record::id(id) AS id, action, permission, gate, input, reason,
     record::id(proposed_by) AS proposed_by, lending, connector, workspace, company,
     created_at, expires_at, state,
     IF decided_by = NONE THEN NONE ELSE record::id(decided_by) END AS decided_by,
     resolved_at, entry, ran,
     array::union(approval_chain ?? [], [record::id(proposed_by)]) AS participants,
     (asked_before ?? []).map(|$one| record::id($one)) AS asked_before";

/// The reason out of the input: its first line, trimmed, at most
/// [`REASON_LONGEST`] characters, and empty when the agent gave none.
fn reason_out(mut input: Value) -> (String, Value) {
    let said = input
        .as_object_mut()
        .and_then(|object| object.remove(REASON))
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    let line = said.lines().next().unwrap_or("").trim();
    (line.chars().take(REASON_LONGEST).collect(), input)
}

/// Keep an agent's call to a gated action as a proposal, chain it, and answer
/// `{"status":"waiting_for_approval","proposal":<id>}`. Nothing of the
/// action runs: no guard, no hook, no handler. The registry calls this for an
/// agent, after the lending it holds, if any, was spent.
pub async fn propose(ctx: &Ctx, def: &ActionDef, gate: &str, input: Value) -> Result<Value> {
    if !input.is_object() {
        return Err(AppError::new("agents.proposal_needs_an_object").with("action", def.name));
    }
    let (reason, input) = reason_out(input);
    let principal = ctx.principal();
    let now = ctx.now();
    let mut expires = now + chrono::Duration::days(DAYS);
    let lending = principal.lendings.first().map(|lent| &lent.id);
    let mut same = json!([
        principal.user,
        lending,
        principal.connector,
        ctx.current_company(),
        def.name,
        def.permission,
        gate,
        input,
        reason
    ]);
    // One proposed from inside somebody else's work is not the same card as
    // one nobody else asked for.
    if let Some(parts) = same.as_array_mut()
        && !ctx.askers().is_empty()
    {
        parts.push(json!(ctx.askers()));
    }
    let key = crate::identity::digest_of(&crate::audit::canonical(Some(&same)));
    let mut id = crate::ids::new_id();
    loop {
        let created = ctx
            .handle()
            .guarded(
                "CREATE type::record('proposal', $id) SET
                pending_key = $pending_key, action = $action,
                permission = $permission,
                gate = $gate,
                input = $input,
                reason = $reason,
                proposed_by = type::record('app_user', $person),
                lending = $lending ?? NONE,
                connector = $connector ?? NONE,
                workspace = $workspace,
                company = $company ?? NONE,
                approval_chain = $participants,
                asked_before = IF array::len($asked_before) = 0 THEN NONE
                    ELSE $asked_before.map(|$one| type::record('app_user', $one)) END,
                created_at = type::datetime($now),
                expires_at = type::datetime($expires)",
            )
            .bind("id", &id)
            .bind("pending_key", &key)
            .bind("action", def.name)
            .bind("permission", def.permission)
            .bind("gate", gate)
            .bind("input", &input)
            .bind("reason", &reason)
            .bind("person", &principal.user)
            .bind("lending", lending)
            .bind("connector", principal.connector.clone())
            .bind("workspace", ctx.tenant().as_str())
            .bind("company", ctx.current_company())
            .bind("participants", ctx.handle().conn().approval_chain.as_ref())
            .bind("asked_before", ctx.askers())
            .bind("now", now)
            .bind("expires", expires)
            .run()
            .await;
        match created {
            Ok(_) => break,
            Err(err) if err.code == "db.duplicate" => {
                let prior: Option<Proposal> = ctx
                    .handle()
                    .conn()
                    .query(format!(
                        "SELECT {FIELDS} FROM proposal WHERE pending_key = $key LIMIT 1"
                    ))
                    .bind(("key", key.clone()))
                    .await
                    .map_err(AppError::from)?
                    .take(0)
                    .map_err(AppError::from)?;
                let prior = prior.ok_or(err)?;
                if prior.expires_at <= now {
                    expire(ctx, &prior, now).await?;
                    continue;
                }
                if prior.entry.is_some() {
                    return Ok(json!({"status":"waiting_for_approval","proposal":prior.id}));
                }
                // The database kept the card but the process never chained it.
                id = prior.id;
                expires = prior.expires_at;
                break;
            }
            Err(err) => return Err(err),
        }
    }
    // The proposal's own entry: the gated action's name, as the agent for its
    // person, under the lending and connector it came by. What it would be
    // called with is shown as the chain shows any input: no secret, no
    // personal value.
    let shown = crate::registry::conceal(def.personal, crate::registry::redact(input));
    let entry = crate::audit::write_asked(
        ctx.handle(),
        crate::audit::Record {
            tenant: ctx.tenant().as_str(),
            action: def.name,
            principal,
            input: Some(shown),
            before: None,
            after: Some(json!({
                "status": "waiting_for_approval",
                "proposal": id,
                "reason": reason,
                "expiresAt": expires,
            })),
            subject: Some(subject(&id)),
        },
        &ctx.asked_by(),
    )
    .await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('proposal', $id) SET entry = $entry
             WHERE state = 'waiting' AND entry = NONE",
        )
        .bind("id", &id)
        .bind("entry", entry.seq)
        .run()
        .await?;
    tracing::info!(
        action = def.name,
        proposal = id,
        actor = principal.user,
        "an agent's gated call was kept as a proposal"
    );
    Ok(json!({ "status": "waiting_for_approval", "proposal": id }))
}

fn subject(id: &str) -> crate::audit::Subject {
    crate::audit::Subject {
        kind: SUBJECT.to_string(),
        id: id.to_string(),
    }
}

/// One proposal, or none by that id.
pub async fn read(handle: &Handle, id: &str) -> Result<Option<Proposal>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM proposal WHERE id = type::record('proposal', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Proposal> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Mark one proposal expired, when it is waiting and past its days, and chain
/// that as the machine's. Answers whether this call was the one that did.
async fn expire(ctx: &Ctx, found: &Proposal, now: DateTime<Utc>) -> Result<bool> {
    let mut committed = ctx
        .handle()
        .guarded(
            "RETURN (UPDATE type::record('proposal', $id)
                SET state = 'expired', pending_key = NONE, resolved_at = type::datetime($now)
                WHERE state = 'waiting' AND expires_at <= type::datetime($now)
                RETURN VALUE record::id(id))",
        )
        .bind("id", &found.id)
        .bind("now", now)
        .run()
        .await?;
    let changed: Vec<String> = committed.answer()?;
    if changed.is_empty() {
        return Ok(false);
    }
    let machine = crate::identity::Principal::system();
    crate::audit::write(
        ctx.handle(),
        crate::audit::Record {
            tenant: ctx.tenant().as_str(),
            action: EXPIRED,
            principal: &machine,
            input: None,
            before: None,
            after: Some(json!({
                "proposal": found.id,
                "proposalEntry": found.entry,
                "action": found.action,
                "proposer": found.proposed_by,
                "expiresAt": found.expires_at,
            })),
            subject: Some(subject(&found.id)),
        },
    )
    .await?;
    Ok(true)
}

/// Whether this person may decide this proposal: the company it was proposed
/// in, and the gated action's own permission, asked as a call of it asks
/// (by the registry running this call, when there is one).
fn may_decide(ctx: &Ctx, found: &Proposal) -> Result<()> {
    if let Some(company) = &found.company
        && ctx.current_company().as_deref() != Some(company.as_str())
    {
        return Err(AppError::forbidden("agents.proposal_of_another_company")
            .with("proposal", found.id.clone())
            .on_field("proposal"));
    }
    match crate::registry::calling() {
        Some(registry) => registry.authorize(ctx, &found.action).map(|_| ()),
        None if crate::permission::allows_for(ctx.principal(), &found.permission) => Ok(()),
        None => Err(AppError::forbidden("action.not_allowed")
            .with("action", found.action.clone())
            .with("permission", found.permission.clone())),
    }
}

/// Approve or reject: a person's own session, the proposal still waiting and
/// inside its days, the company it was made in, the action's own permission,
/// and the second step the action asks for when run directly. Approving runs
/// nothing here; the registry runs the action as this person once this
/// answers (`Registry::call`).
async fn decide(ctx: &Ctx, input: Value, decision: &'static str, name: &str) -> Result<Value> {
    // A person decides, never an agent, a key, a script or the machine: the
    // rule a sensitive act holds (security review 2026-11-27, finding 3).
    if !ctx.principal().is_person() {
        return Err(AppError::forbidden("identity.person_only").with("action", name));
    }
    #[derive(serde::Deserialize)]
    struct Args {
        proposal: String,
    }
    let args: Args = crate::wire::read(input)?;
    let found = read(ctx.handle(), &args.proposal)
        .await?
        .ok_or_else(|| AppError::not_found("agents.no_such_proposal").on_field("proposal"))?;
    if found.state != "waiting" {
        return Err(AppError::forbidden("agents.proposal_decided")
            .with("state", found.state.clone())
            .on_field("proposal"));
    }
    let now = ctx.now();
    if now >= found.expires_at {
        expire(ctx, &found, now).await?;
        return Err(AppError::forbidden("agents.proposal_expired").on_field("proposal"));
    }
    may_decide(ctx, &found)?;
    if decision == "approved"
        && crate::identity::needs_step_up(&found.action)
        && let Some(session) = ctx.principal().session.as_deref()
        && !crate::identity::recently_proven(ctx.handle(), session).await?
    {
        return Err(AppError::forbidden("identity.step_up_needed").with("action", found.action));
    }
    // What was waiting, without what it would be called with: the proposal's
    // own entry already shows that.
    ctx.remember(&json!({
        "proposal": found.id,
        "action": found.action,
        "state": found.state,
        "reason": found.reason,
        "proposer": found.proposed_by,
    }));
    let mut committed = ctx
        .handle()
        .guarded(
            "RETURN (UPDATE type::record('proposal', $id)
                SET state = $decision, pending_key = NONE,
                    decided_by = type::record('app_user', $person),
                    resolved_at = type::datetime($now)
                WHERE state = 'waiting'
                RETURN VALUE record::id(id))",
        )
        .bind("id", &found.id)
        .bind("decision", decision)
        .bind("person", &ctx.principal().user)
        .bind("now", now)
        .run()
        .await?;
    let changed: Vec<String> = committed.answer()?;
    if changed.is_empty() {
        // Somebody else decided it a moment ago.
        return Err(AppError::forbidden("agents.proposal_decided").on_field("proposal"));
    }
    Ok(json!({
        "proposal": found.id,
        "action": found.action,
        "decision": decision,
        "proposer": found.proposed_by,
        "proposalEntry": found.entry,
        "connector": found.connector,
        "lending": found.lending,
    }))
}

/// The action an approved proposal runs and what it is called with, once:
/// none for a proposal not approved, or one already run.
pub async fn to_run(handle: &Handle, id: &str) -> Result<Option<(String, Value)>> {
    let found = approved(handle, id).await?;
    Ok(found.map(|found| (found.action, found.input)))
}

/// The proposal [`to_run`] answers for, whole.
pub(crate) async fn approved(handle: &Handle, id: &str) -> Result<Option<Proposal>> {
    let found = read(handle, id).await?;
    Ok(found.filter(|found| found.state == "approved" && found.ran.is_none()))
}

/// Say on an approved proposal how its run went: `done`, `waiting` (a second
/// person's yes the owner asked for, spec 134), or the code it was refused
/// with. Once; the schema lets nothing else of it change.
pub async fn ran(handle: &Handle, id: &str, how: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('proposal', $id) SET ran = $how
             WHERE state = 'approved' AND ran = NONE",
        )
        .bind("id", id)
        .bind("how", how)
        .run()
        .await?;
    Ok(())
}

/// The proposals waiting that this person could decide now: the company they
/// are working in, the action's permission. One found past its days is marked
/// expired and chained on the way, and not listed. What each would be called
/// with is shown whole to a person; personal values are hidden from anybody
/// else.
pub async fn waiting(ctx: &Ctx) -> Result<Vec<Value>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM proposal WHERE state = 'waiting' ORDER BY created_at ASC"
        ))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Proposal> = response.take(0).map_err(AppError::from)?;
    let now = ctx.now();
    let registry = crate::registry::calling();
    let mut listed = Vec::new();
    for one in found {
        if now >= one.expires_at {
            expire(ctx, &one, now).await?;
            continue;
        }
        if may_decide(ctx, &one).is_err() {
            continue;
        }
        let personal = registry
            .as_ref()
            .and_then(|registry| registry.get(&one.action).ok())
            .map(|def| def.personal)
            .unwrap_or(&[]);
        // The person who decides sees what would run: the number it goes
        // to, the words, the amount, as the agent sent them, or they approve
        // blind. A secret stays hidden, as everywhere.
        // An agent reading the list for its person is shown it as the chain
        // shows it.
        let input = crate::registry::redact(one.input);
        let input = if ctx.principal().is_person() {
            input
        } else {
            crate::registry::conceal(personal, input)
        };
        listed.push(json!({
            "id": one.id,
            "action": one.action,
            "gate": one.gate,
            "reason": one.reason,
            "input": input,
            "proposer": one.proposed_by,
            "connector": one.connector,
            "company": one.company,
            "createdAt": one.created_at,
            "expiresAt": one.expires_at,
        }));
    }
    Ok(listed)
}

/// What each decision is about, for the chain (spec 008): the proposal, so
/// the decision's entry and the proposal's own name the same record.
pub const SUBJECTS: &[crate::registry::SubjectDef] = &[
    crate::registry::SubjectDef {
        action: APPROVE,
        kind: SUBJECT,
        id: "proposal",
    },
    crate::registry::SubjectDef {
        action: REJECT,
        kind: SUBJECT,
        id: "proposal",
    },
];

/// Approve, reject, and the list of what waits. `agents.own` is the coarse
/// gate, held by everybody signed in; the real one is the proposed action's
/// own permission, asked inside. The `agents.` prefix is never lent, so no
/// agent under a lending is offered these.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: APPROVE,
            permission: "agents.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Approve what an agent proposed; it runs as you",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { decide(&ctx, input, "approved", APPROVE).await })
            },
        },
        ActionDef {
            name: REJECT,
            permission: "agents.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Reject what an agent proposed; nothing runs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { decide(&ctx, input, "rejected", REJECT).await })
            },
        },
        ActionDef {
            name: WAITING,
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What agents proposed that you could approve",
            personal: &[],
            handler: |ctx, _| {
                Box::pin(async move { Ok(json!({ "proposals": waiting(&ctx).await? })) })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_is_one_trimmed_line_taken_out_of_the_input() {
        let (reason, input) =
            reason_out(json!({ "id": "x", "agentReason": "  pay it\nsecond line" }));
        assert_eq!(reason, "pay it");
        assert_eq!(input, json!({ "id": "x" }));
        let (reason, _) = reason_out(json!({ "agentReason": "a".repeat(400) }));
        assert_eq!(reason.chars().count(), REASON_LONGEST);
        let (reason, input) = reason_out(json!({ "id": "y" }));
        assert_eq!(reason, "");
        assert_eq!(input, json!({ "id": "y" }));
    }
}
