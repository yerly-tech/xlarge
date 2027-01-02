use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;

use super::policy::applies;
use super::{BULK, WRITE_REQUESTS, any_write, ask_in, gated_write, policy_for};
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity;

/// What a module is asking to have approved.
#[derive(Debug, Clone)]
pub struct Asking<'a> {
    /// What kind of thing this is: `stock.adjustment`.
    pub subject: &'a str,
    /// Which transition of it, where the policy may care.
    pub transition: Option<&'a str>,
    /// The row it is about, for an inbox to name.
    pub about: Option<&'a str>,
    /// What it is worth, where there is such a thing.
    pub amount: Option<Decimal>,
    /// The action to run once it is approved, and what to call it with.
    pub action: &'a str,
    pub input: serde_json::Value,
}

/// Ask for something to be approved.
///
/// Writes the request and its steps, and answers with the request's id. Nothing
/// of the module's own work happens here: a pending request has changed nothing
/// yet, and that is what makes it safe to ask before doing.
///
/// **A request nobody in this workspace could decide is refused now, not left
/// waiting.** "Could" means authority that meets or exceeds what the step asks
/// for, so an owner can decide a manager's step — that part is the ordinary
/// rule (`docs/invariants.md` 127) and not a compromise. What is refused is the
/// case where nobody at all is left: a policy asking for a manager in a
/// workspace whose only people senior enough are the person asking. That
/// request could never be resolved, and the alternative is worse — it would sit
/// for ever, locking the work, with nothing on any screen to say why. So the
/// person is told at the moment they ask, when they can still do something
/// about it.
///
/// **A request belongs to one company** (specs 189 and 199): the company of
/// the record it is about, when that record has one, and otherwise the one the
/// asker is working in. Only that company's people see it and decide it.
pub async fn ask(ctx: &Ctx, asking: Asking<'_>) -> Result<String> {
    let owner = match asking.about {
        Some(about) => company_about(ctx.handle(), about).await?,
        None => None,
    };
    ask_in(ctx, asking, owner.as_deref()).await
}

/// The company of the record a request is about: `table:id`, or the bare id
/// most modules name theirs by. None where the record has no company, and in a
/// workspace with one company, where there is nothing to tell apart.
async fn company_about(handle: &Handle, about: &str) -> Result<Option<String>> {
    if identity::companies(handle).await?.len() <= 1 {
        return Ok(None);
    }
    match about.split_once(':') {
        Some((table, id)) => crate::company::of_record(handle, table, id).await,
        None => crate::company::of_bare_id(handle, about).await,
    }
}

/// Requests that passed every check and are not written yet: the statement
/// and what it binds, for a module to run in the one transaction that also
/// writes the document they come from.
///
/// [`ask_in`] commits a request of its own, so a module that asked first and
/// moved its document on second could be overtaken between the two: the
/// document moved on once and the requests of both callers stayed.
#[derive(Debug, Clone)]
#[must_use = "the requests are not written until the statement is run"]
pub struct Requests {
    /// The ids the requests will have, in the order they were asked.
    pub ids: Vec<String>,
    /// Writes every request and its steps; every value is in `binds`.
    pub statement: &'static str,
    /// What `statement` reads: `$asks`, and nothing else.
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

/// [`ask_in`] for several requests at once, each with the company its work
/// lands in, checked here and written by the caller's own transaction
/// ([`Requests`]). One that could not be asked refuses them all.
pub async fn requests_in(ctx: &Ctx, asked: Vec<(Asking<'_>, Option<&str>)>) -> Result<Requests> {
    let mut ids = Vec::with_capacity(asked.len());
    let mut rows = Vec::with_capacity(asked.len());
    for (asking, company) in asked {
        let (id, row) = checked(ctx, asking, company).await?;
        ids.push(id);
        rows.push(row);
    }
    Ok(Requests {
        ids,
        statement: WRITE_REQUESTS,
        binds: vec![("asks", serde_json::Value::Array(rows))],
    })
}

/// One request, checked and not written: its id and its row of `$asks`.
pub(super) async fn checked(
    ctx: &Ctx,
    asking: Asking<'_>,
    company: Option<&str>,
) -> Result<(String, serde_json::Value)> {
    // A request asks for its own module's work: the subject and the action
    // start with the same module key. The subject chooses the policy and the
    // action chooses the work, so a request whose two halves belonged to
    // different modules would be one module's people approving another
    // module's work. A mistake in code, never a person's, hence internal.
    // A write gated as itself (spec 134) asks for that write and no other.
    let module_of = |name: &str| name.split('.').next().unwrap_or_default().to_string();
    let as_itself = gated_write(asking.subject).is_some_and(|write| write == asking.action);
    if asking.subject != BULK && !as_itself && module_of(asking.subject) != module_of(asking.action)
    {
        return Err(AppError::internal("approvals.action_of_another_module")
            .with("subject", asking.subject)
            .with("action", asking.action));
    }
    let handle = ctx.handle();
    let asker = &ctx.principal().user;
    let company = crate::company::write_company(handle, company)?;
    let policy = policy_for(ctx, asking.subject, asking.transition, asking.amount).await?;

    let automated = ctx.on_delivery()
        || matches!(
            ctx.principal().kind.as_str(),
            "automation" | "script" | "system" | "portal" | "guest" | "public"
        );
    let trigger = if automated {
        handle.conn().triggered_by.as_deref()
    } else {
        Some(asker.as_str())
    };
    let mut result = handle
        .conn()
        .query(
            "RETURN array::len(fn::approval_choices(type::record('company', $company), $action,
            $roles, [], IF $automated THEN NONE ELSE type::record('app_user', $asker) END, [], false,
            fn::continuing_approval($asker, $chain), fn::approval_roster()).choices)",
        )
        .bind(("company", company.clone()))
        .bind(("action", asking.action.to_owned()))
        .bind(("roles", policy.steps.clone()))
        .bind(("automated", automated))
        .bind(("chain", handle.conn().approval_chain.as_ref().clone()))
        .bind(("asker", asker.clone()))
        .await?;
    let count: Option<usize> = result.take(0)?;
    if count.unwrap_or_default() == 0 {
        return Err(AppError::forbidden("approvals.nobody_could_decide_this")
            .with("subject", asking.subject)
            .with("step", policy.steps.len())
            .with("role", policy.steps.last().cloned().unwrap_or_default()));
    }

    let steps: Vec<serde_json::Value> = policy
        .steps
        .iter()
        .enumerate()
        .map(|(position, needs)| {
            serde_json::json!({
                "id": crate::ids::new_id(),
                "position": position,
                "needs_role": needs,
            })
        })
        .collect();

    let id = crate::ids::new_id();
    let row = serde_json::json!({
        "id": id,
        "subject": asking.subject,
        "about": asking.about,
        "transition": asking.transition,
        "amount": asking.amount,
        "asker": asker,
        "company": company,
        "action": asking.action,
        "input": asking.input,
        "reviewed": crate::review::seen(asking.action),
        "steps": steps,
        "received": ctx.received_at(),
        "asked_before": ctx.askers(),
        "approval_chain": handle.conn().approval_chain.as_ref(),
        "trigger": trigger, "automated": automated,
        "on_delivery": ctx.on_delivery(),
        "unknown_origin": handle.conn().unknown_origin,
    });
    Ok((id, row))
}

/// A write asked rather than done (spec 134, decision 4), when the owner put
/// it behind a second person's yes: the request waits in the approvers'
/// inbox, and the write runs with what the asker sent once it is approved.
/// None when no tier gates it, and the write runs now.
pub async fn asked_for_any(
    ctx: &Ctx,
    action: &str,
    input: &serde_json::Value,
) -> Result<Option<serde_json::Value>> {
    asked_for_write(ctx, action, input, None).await
}

pub(crate) async fn asked_for_write(
    ctx: &Ctx,
    action: &str,
    input: &serde_json::Value,
    source: Option<&crate::registry::WriteSource>,
) -> Result<Option<serde_json::Value>> {
    let subject = any_write(action);
    if !applies(ctx.handle(), &subject, None, Decimal::ZERO).await? {
        return Ok(None);
    }
    // What the write is about, for the inbox to name, where it says.
    // A declared create has no target id. An extra field must not
    // redirect the request away from the account or shelf it will use.
    let about = input["id"]
        .as_str()
        .filter(|_| source.is_none_or(|source| source.is_about_its_id()));
    let asking = Asking {
        subject: &subject,
        transition: None,
        about,
        amount: None,
        action,
        input: input.clone(),
    };
    let owner = write_destination(ctx, input, source).await?;
    let request = ask_in(ctx, asking, owner.as_deref()).await?;
    Ok(Some(super::waiting_answer(
        ctx,
        &request,
        serde_json::json!({
            "said": { "code": "approvals.write_waiting", "params": { "action": action } },
        }),
    )))
}

/// Resolve again at execution, even for a request filed before the
/// action declared its destination. Never trust a caller-supplied id
/// in place of the declared lookup.
pub(crate) async fn write_destination(
    ctx: &Ctx,
    input: &serde_json::Value,
    source: Option<&crate::registry::WriteSource>,
) -> Result<Option<String>> {
    if let Some(source) = source {
        source.company(ctx, input).await
    } else if let Some(id) = input["id"].as_str() {
        company_about(ctx.handle(), id).await
    } else {
        Ok(None)
    }
}

/// A write to run once its request is approved.
#[derive(Debug, Clone)]
pub struct ApprovedWrite {
    pub received_at: chrono::DateTime<chrono::Utc>,
    /// The company that was asked to approve the write.
    pub company: String,
    pub action: String,
    pub input: serde_json::Value,
    /// What the asker's card showed, when an assistant's card asked
    /// (`crate::review`): the approved write is held to it as the press was.
    pub reviewed: Option<String>,
    /// Everybody who had a hand in asking for it, the first to ask first and
    /// the request's own asker last.
    pub asked_by: Vec<String>,
    pub(crate) approval_chain: Vec<String>,
    pub(crate) unknown_origin: bool,
}

/// Everybody who asked for a request, as ids: whoever asked for what it came
/// out of, then its own asker.
const ASKED_BY: &str =
    "array::distinct(array::concat(asked_before ?? recovered_askers ?? [], IF on_delivery = true THEN [] ELSE [requested_by] END))
     .map(|$one| record::id($one)) AS asked_by";

fn ids_in(list: &serde_json::Value) -> Vec<String> {
    let ids = list.as_array().into_iter().flatten();
    ids.filter_map(|id| id.as_str().map(str::to_string))
        .collect()
}

/// The write an approved request gates as itself, and what it was asked
/// with: what the registry runs once the last step said yes (spec 134). None
/// for a request of any other kind, one not approved, and one that ran.
pub async fn approved_write(handle: &Handle, request: &str) -> Result<Option<ApprovedWrite>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT subject, action, input, reviewed, unknown_origin, {ASKED_BY}, fn::approval_chain(id) AS participants,
                    fn::prior_signers(id).map(|$p| record::id($p)) AS signers,
                    time::format(created_at, '%+') AS received,
                    record::id(company ?? company:the) AS company
             FROM type::record('approval_request', $request)
             WHERE state = 'approved' AND ran = NONE
               AND ($every OR (record::id(company ?? company:the) IN $mine
                    AND record::id(company ?? company:the) = $here))"
        ))
        .bind(visibility(handle))
        .bind(("request", request.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().and_then(|row| {
        let subject = row["subject"].as_str()?;
        let action = row["action"].as_str()?;
        let company = row["company"].as_str()?;
        let received_at = row["received"].as_str()?.parse().ok()?;
        (gated_write(subject) == Some(action)).then(|| ApprovedWrite {
            received_at,
            company: company.to_owned(),
            action: action.to_string(),
            input: row["input"].clone(),
            reviewed: row["reviewed"].as_str().map(str::to_string),
            asked_by: Ctx::asking_accounts(
                ids_in(&row["asked_by"])
                    .into_iter()
                    .chain(ids_in(&row["signers"])),
            ),
            approval_chain: ids_in(&row["participants"]),
            unknown_origin: row["unknown_origin"] == true,
        })
    }))
}

/// Say on an approved request how its write went: `done`, or the code it
/// was refused with. Once; the schema lets nothing else of it change.
pub async fn ran(handle: &Handle, request: &str, how: &str) -> Result<()> {
    ran_with_record(handle, request, how, None).await
}

pub(crate) async fn ran_with_record(
    handle: &Handle,
    request: &str,
    how: &str,
    written: Option<&str>,
) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('approval_request', $request) SET ran = $how, written = $written ?? NONE
             WHERE state = 'approved' AND ran = NONE",
        )
        .bind("request", request)
        .bind("how", how)
        .bind("written", written)
        .run()
        .await?;
    Ok(())
}

/// The same request once more, for the same asker and the same deciders: its
/// write was allowed and met a module that is read-only, so nothing was
/// written and the yes was spent on nothing. The request that was decided
/// stays decided and names this one, as it does when an approved write asks
/// again, and this one can be approved once the module is open.
pub(crate) async fn asked_again(ctx: &Ctx, request: &str) -> Result<String> {
    let handle = ctx.handle();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT position, needs_role FROM approval_step
             WHERE request = type::record('approval_request', $request) ORDER BY position;
             SELECT {ASKED_BY}, fn::prior_signers(id).map(|$p| record::id($p)) AS signers
             FROM type::record('approval_request', $request);"
        ))
        .bind(("request", request.to_string()))
        .await
        .map_err(AppError::from)?;
    let steps: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let old: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
    let (asked, signed) = old
        .first()
        .map(|row| (ids_in(&row["asked_by"]), ids_in(&row["signers"])))
        .unwrap_or_default();
    // Keep a proposer of the decision too. The unspent approval itself
    // contributes no new account: whoever signed it asked for nothing.
    let people: Vec<&String> = ctx
        .askers()
        .iter()
        .filter(|one| asked.contains(one) || !signed.contains(one))
        .collect();
    let steps: Vec<serde_json::Value> = steps
        .into_iter()
        .map(|mut step| {
            step["id"] = crate::ids::new_id().into();
            step
        })
        .collect();
    let id = crate::ids::new_id();
    handle
        .guarded(
            "LET $old = (SELECT * FROM type::record('approval_request', $request)
                 WHERE state = 'approved' AND ran = NONE)[0];
             IF $old = NONE { THROW '{\"code\":\"approvals.already_resolved\"}' };
             LET $new = type::record('approval_request', $id);
             CREATE $new SET
                 subject = $old.subject, about = $old.about, transition = $old.transition,
                 amount = $old.amount, requested_by = $old.requested_by,
                 company = $old.company, action = $old.action, input = $old.input,
                 approval_chain = $old.approval_chain, triggered_by = $old.triggered_by, automated = $old.automated,
                 reviewed = $old.reviewed, on_delivery = $old.on_delivery, unknown_origin = $old.unknown_origin,
                 asked_before = $people.map(|$one| type::record('app_user', $one));
             FOR $at IN $steps {
                 CREATE type::record('approval_step', $at.id) SET
                     request = $new, position = $at.position, needs_role = $at.needs_role
             };
             UPDATE type::record('approval_request', $request) SET
                 ran = 'waiting', written = $id;",
        )
        .bind("request", request)
        .bind("id", &id)
        .bind("people", people)
        .bind("steps", steps)
        .run()
        .await?;
    Ok(id)
}

/// Give every request still waiting from before requests had a company its
/// company (identity schema 102): its record's, else its asker's only company,
/// else `company:the`. A resolved one is sealed and is never decided again.
/// Run on the machine's open handle by the upgrade; a second run finds none.
pub async fn assign_companies(handle: &Handle) -> Result<()> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Old {
        id: String,
        about: Option<String>,
        requested_by: String,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, about, record::id(requested_by) AS requested_by
             FROM approval_request WHERE state = 'pending' AND company = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = response.take(0).map_err(AppError::from)?;
    for row in old {
        let owner = match row.about.as_deref() {
            Some(about) => company_about(handle, about).await?,
            None => None,
        };
        let company = match owner {
            Some(company) => company,
            None => match identity::companies_of(handle, &row.requested_by)
                .await?
                .as_slice()
            {
                [only] => only.clone(),
                _ => identity::DEFAULT_COMPANY.to_string(),
            },
        };
        belongs_to(handle, &row.id, &company).await?;
    }
    Ok(())
}

/// What happened to one request, as recorded on the request itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestOutcome {
    /// At least one decision is outstanding.
    Waiting,
    /// Approved without a recorded execution result. The write could be
    /// running or the server could have stopped. Never retry from this alone.
    ExecutionUnknown,
    /// A person said no.
    Rejected,
    /// The write succeeded. Older requests and writes that return no id
    /// have no known record. The input and the subject are never evidence.
    Ran { record: Option<String> },
    /// A person said yes but the write failed with this code.
    Refused { code: String },
}

// The inbox's company rule also applies to the request itself. A gated
// write is visible only in the current company. The action names its module,
// even for a bulk request whose subject belongs to the platform.
const VISIBLE: &str = "
    ($all_modules OR string::split(action, '.')[0] IN $modules)
    AND ($every OR (record::id(company ?? company:the) IN $mine
        AND (string::starts_with(subject, 'action:') = false
             OR record::id(company ?? company:the) = $here)))";

fn visibility(handle: &Handle) -> serde_json::Value {
    let scope = handle.company_scope();
    serde_json::json!({
        "all_modules": scope.approval_modules.is_none(),
        "modules": scope.approval_modules.as_deref().cloned().unwrap_or_default(),
        "every": !scope.restricted,
        "mine": scope.companies,
        "here": scope.current.unwrap_or_default(),
    })
}

/// Read up to [`crate::page::MAX_LIMIT`] request ids, counting follow-ups
/// against the same budget. Only requested keys are returned. An invisible,
/// missing, cyclic or incomplete chain has no entry.
pub async fn outcomes(handle: &Handle, ids: &[String]) -> Result<BTreeMap<String, RequestOutcome>> {
    let limit = crate::page::MAX_LIMIT as usize;
    if ids.len() > limit {
        return Err(AppError::new("action.bad_input")
            .on_field("ids")
            .with("most", limit));
    }
    let keys: BTreeSet<_> = ids.iter().filter(|id| !id.is_empty()).cloned().collect();
    if keys.is_empty() {
        return Ok(BTreeMap::new());
    }
    // One query. Read each level in a batch, marking even missing ids as
    // visited. Never fetch more than the remaining budget.
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(format!(
            "RETURN {{
                LET $step = |$batch, $i| {{
                    IF array::len($batch.next) = 0 {{ RETURN $batch }};
                    LET $seen = array::concat($batch.seen, $batch.next);
                    LET $rows = (SELECT record::id(id) AS id, state, subject, ran, written
                        FROM array::map($batch.next, |$id| type::record('approval_request', $id))
                        WHERE {VISIBLE});
                    LET $links = array::flatten(array::map($rows[WHERE ran = 'waiting'],
                        |$row| string::split($row.written ?? '', ' ')));
                    LET $next = array::complement(array::distinct($links), array::append($seen, ''));
                    RETURN {{ seen: $seen, rows: array::concat($batch.rows, $rows),
                              next: array::slice($next, 0, $limit - array::len($seen)) }};
                }};
                LET $first = $step({{seen: [], next: $ids, rows: []}}, 0);
                IF array::len($first.next) = 0 {{ RETURN $first.rows }};
                RETURN array::fold($rounds, $first, $step).rows;
            }}"
        ))
        .bind(("ids", keys.iter().cloned().collect::<Vec<_>>()))
        .bind(("limit", limit))
        .bind(("rounds", (keys.len()..limit).collect::<Vec<_>>()))
        .bind(visibility(handle))
        .await?
        .take(0)?;
    let found = rows
        .into_iter()
        .filter_map(|row| Some((row["id"].as_str()?.to_owned(), row)))
        .collect();
    let mut resolved = BTreeMap::new();
    Ok(keys
        .into_iter()
        .filter_map(|id| {
            let result = resolve(&found, &mut resolved, &id)?;
            Some((id, result))
        })
        .collect())
}

// Reserve the key before descending. A second visit to an unfinished key
// is a cycle. Shared tails are evaluated once, including a hidden tail.
fn resolve(
    found: &BTreeMap<String, serde_json::Value>,
    resolved: &mut BTreeMap<String, Option<RequestOutcome>>,
    id: &str,
) -> Option<RequestOutcome> {
    if let Some(result) = resolved.get(id) {
        return result.clone();
    }
    let row = found.get(id)?;
    resolved.insert(id.to_owned(), None);
    let result = if row["ran"] == "waiting" {
        let links = row["written"].as_str()?;
        let mut children = links
            .split_whitespace()
            .map(|key| resolve(found, resolved, key));
        let first = children.next()??;
        children.try_fold(first, |left, right| Some(combine(left, right?)))?
    } else {
        outcome(row)
    };
    resolved.insert(id.to_owned(), Some(result.clone()));
    Some(result)
}

// A write may ask for several approvals. A refusal stops it. Otherwise
// report an uncertain execution before waiting, then the first known id.
fn combine(left: RequestOutcome, right: RequestOutcome) -> RequestOutcome {
    use RequestOutcome::*;
    match (left, right) {
        (Rejected, _) | (_, Rejected) => Rejected,
        (refused @ Refused { .. }, _) | (_, refused @ Refused { .. }) => refused,
        (ExecutionUnknown, _) | (_, ExecutionUnknown) => ExecutionUnknown,
        (Waiting, _) | (_, Waiting) => Waiting,
        (Ran { record: a }, Ran { record: b }) => Ran { record: a.or(b) },
    }
}

pub(super) fn outcome(row: &serde_json::Value) -> RequestOutcome {
    let ran = || RequestOutcome::Ran {
        record: row["written"].as_str().map(str::to_owned),
    };
    match row["state"].as_str() {
        Some("rejected") => RequestOutcome::Rejected,
        // A module effect runs inside the decision. Only a write gated as
        // itself has a gap between approval and execution.
        Some("approved") if row["subject"].as_str().and_then(gated_write).is_none() => ran(),
        Some("approved") => match row["ran"].as_str() {
            None | Some("db.outcome_unknown") => RequestOutcome::ExecutionUnknown,
            Some("waiting") => RequestOutcome::Waiting,
            Some("done") => ran(),
            Some(code) => RequestOutcome::Refused {
                code: code.to_owned(),
            },
        },
        _ => RequestOutcome::Waiting,
    }
}

/// A pending request with the company its work belongs to.
#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
pub struct WaitingRequest {
    pub id: String,
    pub company: String,
    pub input: serde_json::Value,
}

/// The caller's visible pending requests for this subject, including company.
pub async fn waiting_under_with_company(
    handle: &Handle,
    subject: &str,
) -> Result<Vec<WaitingRequest>> {
    handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, input, record::id(company ?? company:the) AS company
             FROM approval_request WHERE state = 'pending' AND subject = $subject AND {VISIBLE}"
        ))
        .bind(("subject", subject.to_owned()))
        .bind(visibility(handle))
        .await?
        .take(0)
        .map_err(AppError::from)
}

/// The original id and input pairs from [`waiting_under_with_company`].
pub async fn waiting_under(
    handle: &Handle,
    subject: &str,
) -> Result<Vec<(String, serde_json::Value)>> {
    Ok(waiting_under_with_company(handle, subject)
        .await?
        .into_iter()
        .map(|row| (row.id, row.input))
        .collect())
}

/// Say which company a waiting request belongs to.
pub async fn belongs_to(handle: &Handle, request: &str, company: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('approval_request', $request)
             SET company = type::record('company', $company)
             WHERE state = 'pending' AND company != type::record('company', $company)",
        )
        .bind("request", request)
        .bind("company", company)
        .run()
        .await?;
    Ok(())
}
