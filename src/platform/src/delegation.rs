//! Lent approval authority (spec 025).
//!
//! A person lends their approval authority to another person of this
//! workspace for a range of days, with a reason — "on leave; Ayse approves for
//! me". While the range runs and it has not been ended, the delegate decides a
//! step their own role does not reach at the lender's, never higher, never on
//! a request the lender or the delegate asked, and the step names both. The
//! database decides all of that when the step is decided
//! (`schema/tenant.surql`, `approval_step_is_not_decided_by_whoever_asked`);
//! this file is the way a person makes one, ends one, and the way `decide`
//! finds whose authority it is using.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Role;
use crate::page::{Cursor, Listing, Page};
use crate::registry::{ActionDef, ActionKind};
use crate::wire::read;

const FIELDS: &str = "record::id(id) AS id, lender.email AS lender, delegate.email AS delegate, \
     starts_on, ends_on, reason, \
     IF ended_at = NONE THEN NONE ELSE <string> ended_at END AS ended_at, \
     ended_at = NONE AND starts_at <= time::now() AND ends_at > time::now() AS running, \
     <string> created_at AS created_at";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Delegation {
    pub id: String,
    /// Whose authority, and to whom, by their addresses.
    pub lender: Option<String>,
    pub delegate: Option<String>,
    pub starts_on: String,
    pub ends_on: String,
    pub reason: String,
    pub ended_at: Option<String>,
    /// Its days are running and it has not been ended.
    pub running: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lending {
    /// The delegate, by their address.
    pub delegate: String,
    pub starts_on: String,
    pub ends_on: String,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ById {
    id: String,
}

fn a_day(text: &str, field: &str) -> Result<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("approvals.bad_day").on_field(field))
}

pub async fn get(handle: &Handle, id: &str) -> Result<Delegation> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('approval_delegation', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Delegation> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("approvals.no_such_delegation").on_field("id"))
}

/// A page of delegations, newest first: every one for an owner or a manager,
/// and the ones a person lent or was lent for anybody else.
pub async fn list(ctx: &Ctx, page: Page) -> Result<Listing<Delegation>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if !matches!(ctx.principal().role, Role::Owner | Role::Manager) {
        conditions.push(
            "(lender = type::record('app_user', $me) OR delegate = type::record('app_user', $me))",
        );
        binds.push(("me", serde_json::json!(ctx.principal().user)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(lender.email) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(delegate.email) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(reason) CONTAINS fn::fold_key($query))",
        );
    }
    crate::page::read(
        ctx.handle(),
        crate::page::Source {
            table: "approval_delegation",
            fields: FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Delegation| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// Somebody a person may lend to: anybody else of this workspace who can
/// still sign in, by address or name.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub email: String,
    pub name: String,
}

pub async fn candidates(ctx: &Ctx, page: Page) -> Result<Listing<Candidate>> {
    let listed = crate::identity::people_page(ctx.handle(), &page, true, Some(ctx.actor())).await?;
    Ok(Listing {
        rows: listed
            .rows
            .into_iter()
            .map(|user| Candidate {
                id: user.id,
                name: user.name,
                email: user.email,
            })
            .collect(),
        next_cursor: listed.next_cursor,
    })
}

/// The signed-in person lends their own approval authority.
pub async fn lend(ctx: &Ctx, input: Lending) -> Result<Delegation> {
    let handle = ctx.handle();
    // Lent by a person at a keyboard, as a decision is made by one: never by
    // a key or an agent acting for them.
    if ctx.principal().kind != "person" {
        return Err(AppError::forbidden("approvals.a_person_lends")
            .with("kind", ctx.principal().kind.clone()));
    }
    let delegate = crate::identity::get_user(handle, input.delegate.trim())
        .await
        .map_err(|_| AppError::not_found("approvals.no_such_person").on_field("delegate"))?;
    if delegate.id == ctx.principal().user {
        return Err(AppError::new("approvals.lend_to_oneself").on_field("delegate"));
    }
    let starts = a_day(&input.starts_on, "startsOn")?;
    let ends = a_day(&input.ends_on, "endsOn")?;
    if ends < starts {
        return Err(AppError::new("approvals.ends_before_it_starts").on_field("endsOn"));
    }
    if ends < ctx.today().date {
        return Err(AppError::new("approvals.day_gone_by").on_field("endsOn"));
    }
    let reason = input.reason.trim().to_string();
    if reason.is_empty() {
        return Err(AppError::new("field.required").on_field("reason"));
    }
    let timezone = ctx.timezone().to_string();
    let first = crate::clock::LocalDay {
        date: starts,
        timezone: timezone.clone(),
    };
    let last = crate::clock::LocalDay {
        date: ends,
        timezone,
    };
    let id = crate::ids::new_id();
    handle
        .guarded(concat!(
            crate::identity::who_else_knows!(),
            "CREATE type::record('approval_delegation', $id) SET
                 lender = type::record('app_user', $lender),
                 delegate = type::record('app_user', $delegate),
                 starts_on = $starts_on, ends_on = $ends_on,
                 starts_at = <datetime> $starts_at, ends_at = <datetime> $ends_at,
                 reason = $reason, given = $mark;"
        ))
        .bind(
            "from",
            ctx.principal()
                .session
                .as_deref()
                .map_or_else(|| serde_json::json!({}), crate::identity::made_in),
        )
        .bind("id", id.clone())
        .bind("lender", ctx.principal().user.clone())
        .bind("delegate", delegate.id)
        .bind("starts_on", starts.to_string())
        .bind("ends_on", ends.to_string())
        .bind("starts_at", first.starts_at())
        .bind("ends_at", last.ends_at())
        .bind("reason", reason)
        .run()
        .await?;
    get(handle, &id).await
}

/// The row a leave's approval writes (spec 167): the same delegation a person
/// lends by hand, for the leave's days, created in the transaction that marks
/// the leave approved.
///
/// `update` is the module's own leave update, one statement list that sets
/// `delegation = $delegation` and moves the leave's version; it is spliced
/// into the batch the way an [`crate::approval::EffectDef`] body is, and for
/// the same reason: a server that stops between the approval and the
/// delegation must leave neither. `binds` are the names that update reads.
///
/// Unlike [`lend`], a range whose end has gone by is written: a leave approved
/// late is still the leave's range, it simply never runs. A person who is gone
/// by approval writes no row, and the leave is approved all the same. So is a
/// leave asked for before version 117: nothing says whose session it was asked
/// in, so it lends nothing, and its person can lend by hand. The
/// checks it shares with [`lend`] — another person, an end not before its
/// start — are the ones the schema and the caller already keep.
pub struct LeaveLending<'a> {
    /// The leave's person, whose authority is lent.
    pub lender: &'a str,
    /// The leave, whose id what was kept at the ask is under.
    pub leave: &'a str,
    /// The person named at the ask, or none when they are gone.
    pub delegate: Option<&'a str>,
    pub from: chrono::NaiveDate,
    pub to: chrono::NaiveDate,
    pub half_first: bool,
    pub half_last: bool,
    /// The live delegation this change replaces, ended in the same batch.
    pub end: Option<&'a str>,
    /// Who ends it.
    pub ended_by: &'a str,
    /// The leave's own update, with `$delegation` in scope.
    pub update: &'static str,
    /// What `update` reads, bound with values.
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

/// Sets `$kept`: what was kept when the leave was asked for ([`ask_for_leave`]),
/// taken from its row, or, for a shorter range, what the row it replaces says.
/// What ended does not run again. The row is deleted, not only read, so a
/// change of role that ends it at this moment collides with this transaction.
const KEPT_AT_THE_ASK: &str = "LET $kept = IF ($end ?? NONE) = NONE {
         (DELETE type::record('delegation_asked', $leave) RETURN BEFORE)[0]
     } ELSE {
         (SELECT given, ended_at FROM type::record('approval_delegation', $end))[0]
     };";

/// A leave asked for, with the person it names to approve meanwhile. Naming
/// one is lending to them, so the mark is taken now, in the session or with
/// the key that asks, as [`lend`] takes it. It waits in `delegation_asked`
/// under the leave's own id, where it lends nothing, and ends as what is lent
/// does. `update` writes the leave, in the same transaction.
pub struct LeaveAsked<'a> {
    pub leave: &'a str,
    /// The person named, or none: then nothing is kept.
    pub delegate: Option<&'a str>,
    pub update: &'static str,
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

pub async fn ask_for_leave(ctx: &Ctx, asked: LeaveAsked<'_>) -> Result<()> {
    let here = ctx.principal().session.as_deref();
    let from = here
        .filter(|_| asked.delegate.is_some())
        .map_or_else(|| serde_json::json!({}), crate::identity::made_in);
    let body = format!(
        "{}
         IF ($delegate ?? NONE) != NONE {{
             CREATE type::record('delegation_asked', $leave) SET
                 lender = type::record('app_user', $lender), given = $mark;
         }};
         {}",
        crate::identity::who_else_knows!(),
        asked.update
    );
    let mut guarded = ctx
        .handle()
        .guarded(body)
        .bind("from", from)
        .bind("leave", asked.leave.to_string())
        .bind("lender", ctx.principal().user.clone())
        .bind("delegate", asked.delegate.map(str::to_string));
    for (name, value) in asked.binds {
        guarded = guarded.bind(name, value);
    }
    guarded.run().await?;
    Ok(())
}

/// What the person a leave names has of it.
#[derive(Debug, Clone, Copy, Deserialize, SurrealValue)]
pub struct LeaveLends {
    /// They can no longer sign in here.
    pub gone: bool,
    /// What was kept at the ask, or written by the approval, has not ended.
    pub lends: bool,
}

pub async fn leave_lends(
    handle: &Handle,
    leave: &str,
    delegate: &str,
    delegation: Option<&str>,
) -> Result<LeaveLends> {
    let (table, id) = delegation.map_or(("delegation_asked", leave), |id| {
        ("approval_delegation", id)
    });
    let mut response = handle
        .conn()
        .query(
            "RETURN {
                 gone: array::len((SELECT VALUE id FROM type::record('app_user', $delegate)
                     WHERE state NOT IN ['disabled', 'deleted'])) = 0,
                 lends: array::len((SELECT VALUE id FROM type::record($table, $id)
                     WHERE ended_at = NONE)) > 0
             }",
        )
        .bind(("delegate", delegate.to_string()))
        .bind(("table", table))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LeaveLends> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("db.unexpected"))
}

pub async fn lend_for_leave(ctx: &Ctx, lending: LeaveLending<'_>) -> Result<Option<Delegation>> {
    if lending.delegate == Some(lending.lender) {
        return Err(AppError::new("approvals.lend_to_oneself").on_field("delegate"));
    }
    if lending.to < lending.from {
        return Err(AppError::new("approvals.ends_before_it_starts").on_field("endsOn"));
    }
    let timezone = ctx.timezone().to_string();
    let starts_on = lending.from.format("%Y-%m-%d").to_string();
    let ends_on = lending.to.format("%Y-%m-%d").to_string();
    let first = crate::clock::LocalDay {
        date: lending.from,
        timezone: timezone.clone(),
    };
    let last = crate::clock::LocalDay {
        date: lending.to,
        timezone,
    };
    // A half first day starts at noon on it, and a half last day ends at noon
    // on it (spec 112's own half-day rule). A weekend inside the range is
    // inside the authority: the days counted for the balance are working days,
    // but the person is away for the calendar range.
    let starts_at = if lending.half_first {
        first.noon_at()
    } else {
        first.starts_at()
    };
    let ends_at = if lending.half_last {
        last.noon_at()
    } else {
        last.ends_at()
    };
    // Never the leave's note: a sick note is personal data, and this row is
    // not declared personal (spec 167, decision 5).
    let reason = format!("Leave, {starts_on} to {ends_on}");
    let id = crate::ids::new_id();
    let body = format!(
        "{KEPT_AT_THE_ASK}
         IF ($end ?? NONE) != NONE {{
             UPDATE type::record('approval_delegation', $end) SET
                 ended_at = time::now(), ended_by = type::record('app_user', $ended_by)
                 WHERE ended_at = NONE;
         }};
         LET $delegate = IF ($delegate_id ?? NONE) = NONE THEN NONE
             ELSE (SELECT VALUE id FROM type::record('app_user', $delegate_id))[0]
         END;
         LET $gone = IF $delegate = NONE THEN true
             ELSE array::len((SELECT VALUE id FROM app_user
                 WHERE id = $delegate AND state IN ['disabled', 'deleted'])) > 0 END;
         LET $delegation = IF $gone OR $kept = NONE THEN NONE
             ELSE type::record('approval_delegation', $new_id) END;
         IF $delegation != NONE {{
             CREATE $delegation SET
                 lender = type::record('app_user', $lender),
                 delegate = $delegate,
                 starts_on = $starts_on, ends_on = $ends_on,
                 starts_at = <datetime> $starts_at, ends_at = <datetime> $ends_at,
                 reason = $delegation_reason, given = $kept.given,
                 ended_at = $kept.ended_at;
         }};
         {update}
         RETURN {{ delegation: IF $delegation = NONE THEN NONE
                   ELSE record::id($delegation) END }};",
        update = lending.update
    );
    let mut guarded = ctx
        .handle()
        .guarded(body)
        .bind("new_id", id)
        .bind("delegate_id", lending.delegate.map(str::to_string))
        .bind("lender", lending.lender.to_string())
        .bind("leave", lending.leave.to_string())
        .bind("end", lending.end.map(str::to_string))
        .bind("ended_by", lending.ended_by.to_string())
        .bind("starts_on", starts_on)
        .bind("ends_on", ends_on)
        .bind("starts_at", starts_at.to_rfc3339())
        .bind("ends_at", ends_at.to_rfc3339())
        .bind("delegation_reason", reason);
    for (name, value) in lending.binds {
        guarded = guarded.bind(name, value);
    }
    let mut committed = guarded.run().await?;
    let answer: Option<serde_json::Value> = committed.answer()?;
    let written = answer
        .as_ref()
        .and_then(|answer| answer["delegation"].as_str())
        .map(str::to_string);
    match written {
        Some(id) => Ok(Some(get(ctx.handle(), &id).await?)),
        None => Ok(None),
    }
}

/// One transaction that ends a leave's delegation and moves the leave, for a
/// withdrawal, a refusal and an approval that lends nothing (spec 167), and
/// leaves nothing of what was kept at the ask. `update` is the module's own
/// body, spliced the way [`lend_for_leave`] splices it. A row already ended is
/// left alone, and the leave still moves.
pub struct LeaveEnding<'a> {
    pub leave: &'a str,
    /// The delegation the leave points at, or none for an asked leave.
    pub delegation: Option<&'a str>,
    pub ended_by: &'a str,
    pub update: &'static str,
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

pub async fn end_for_leave(ctx: &Ctx, ending: LeaveEnding<'_>) -> Result<()> {
    let body = format!(
        "DELETE type::record('delegation_asked', $leave);
         IF ($delegation ?? NONE) != NONE {{
             UPDATE type::record('approval_delegation', $delegation) SET
                 ended_at = time::now(), ended_by = type::record('app_user', $ended_by)
                 WHERE ended_at = NONE;
         }};
         {update}",
        update = ending.update
    );
    let mut guarded = ctx
        .handle()
        .guarded(body)
        .bind("leave", ending.leave.to_string())
        .bind("delegation", ending.delegation.map(str::to_string))
        .bind("ended_by", ending.ended_by.to_string());
    for (name, value) in ending.binds {
        guarded = guarded.bind(name, value);
    }
    guarded.run().await?;
    Ok(())
}

/// Ended now, by its lender or an owner; an ended one stays ended.
pub async fn end(ctx: &Ctx, id: &str) -> Result<Delegation> {
    let handle = ctx.handle();
    let found = get(handle, id).await?;
    if found.ended_at.is_some() {
        return Err(AppError::new("approvals.delegation_ended").on_field("id"));
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(lender) FROM type::record('approval_delegation', $id)")
        .bind(("id", found.id.clone()))
        .await
        .map_err(AppError::from)?;
    let lender: Option<String> = response.take(0).map_err(AppError::from)?;
    if lender.as_deref() != Some(ctx.principal().user.as_str())
        && ctx.principal().role != Role::Owner
    {
        return Err(AppError::forbidden("approvals.not_your_delegation").on_field("id"));
    }
    handle
        .guarded(
            "UPDATE type::record('approval_delegation', $id) SET ended_at = time::now(),
                 ended_by = type::record('app_user', $by);",
        )
        .bind("id", found.id.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(handle, &found.id).await
}

/// Whose lent authority `decider` decides `step` on: none when their own
/// reaches, and otherwise the first lender, by when they lent, whose
/// delegation to them runs now, whose own role reaches the step, who is in the
/// request's company, who can still sign in and who did not ask. The database checks the same when the
/// step is written; this only finds whom to name.
pub(crate) async fn lender_for(
    handle: &Handle,
    decider: &str,
    step: &str,
) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "LET $s = (SELECT * FROM type::record('approval_step', $step))[0];
             LET $r = (SELECT * FROM $s.request)[0];
             LET $me = (SELECT * FROM type::record('app_user', $decider))[0];
             LET $need = fn::role_rank($s.needs_role);
             LET $lent = IF $me = NONE OR fn::role_rank($me.role) >= $need THEN []
                 ELSE (SELECT VALUE lender FROM approval_delegation
                       WHERE delegate = $me.id AND ended_at = NONE
                             AND starts_at <= time::now() AND ends_at > time::now()
                             AND lender != $r.requested_by
                       ORDER BY created_at) END;
             LET $able = (SELECT VALUE record::id(id) FROM app_user
                          WHERE id IN $lent AND state NOT IN ['disabled', 'deleted']
                                AND fn::in_company(id, $r.company ?? type::record('company', 'the'))
                                AND fn::role_rank(role) >= $need);
             RETURN $able[0];",
        )
        .bind(("step", step.to_string()))
        .bind(("decider", decider.to_string()))
        .await
        .map_err(AppError::from)?;
    let last = response.num_statements().saturating_sub(1);
    let found: Option<String> = response.take(last).map_err(AppError::from)?;
    Ok(found)
}

/// The lender a decided step names, by their address.
pub(crate) async fn named_on(handle: &Handle, step: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE on_behalf_of.email FROM type::record('approval_step', $step)
             WHERE on_behalf_of != NONE",
        )
        .bind(("step", step.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "approvals.delegations",
            permission: "approvals.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Approval authority lent: every one for an owner or a manager, one's own for others",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { out(&list(&ctx, read(input)?).await?) }),
        },
        ActionDef {
            name: "approvals.candidates",
            permission: "approvals.approve",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whom one may lend one's approval authority to: anybody else who can sign in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&candidates(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "approvals.lend",
            permission: "approvals.approve",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Lend one's own approval authority to another person for a range of days",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { out(&lend(&ctx, read(input)?).await?) }),
        },
        ActionDef {
            name: "approvals.end_delegation",
            permission: "approvals.approve",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "End lent approval authority now: its lender's, or an owner's",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&end(&ctx, &at.id).await?)
                })
            },
        },
    ]
}
