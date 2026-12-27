use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;

use super::policy::{applies, who_could_decide};
use super::{BULK, WRITE_REQUESTS, any_write, ask_in, gated_write, policy_for};
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::{self, Role};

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

    for (position, needs) in policy.steps.iter().enumerate() {
        let needs: Role = needs.parse()?;
        if who_could_decide(handle, needs, asker, &company)
            .await?
            .is_empty()
        {
            return Err(AppError::forbidden("approvals.nobody_could_decide_this")
                .with("subject", asking.subject)
                .with("step", position + 1)
                .with("role", needs.as_str()));
        }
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
    let subject = any_write(action);
    if !applies(ctx.handle(), &subject, None, Decimal::ZERO).await? {
        return Ok(None);
    }
    // What the write is about, for the inbox to name, where it says.
    let about = input
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let request = ask(
        ctx,
        Asking {
            subject: &subject,
            transition: None,
            about: about.as_deref(),
            amount: None,
            action,
            input: input.clone(),
        },
    )
    .await?;
    Ok(Some(super::waiting_answer(
        ctx,
        &request,
        serde_json::json!({
            "said": { "code": "approvals.write_waiting", "params": { "action": action } },
        }),
    )))
}

/// A write to run once its request is approved.
#[derive(Debug, Clone)]
pub struct ApprovedWrite {
    pub action: String,
    pub input: serde_json::Value,
    /// What the asker's card showed, when an assistant's card asked
    /// (`crate::review`): the approved write is held to it as the press was.
    pub reviewed: Option<String>,
}

/// The write an approved request gates as itself, and what it was asked
/// with: what the registry runs once the last step said yes (spec 134). None
/// for a request of any other kind, one not approved, and one that ran.
pub async fn approved_write(handle: &Handle, request: &str) -> Result<Option<ApprovedWrite>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT subject, action, input, reviewed FROM type::record('approval_request', $request)
             WHERE state = 'approved' AND ran = NONE",
        )
        .bind(("request", request.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().and_then(|row| {
        let subject = row["subject"].as_str()?;
        let action = row["action"].as_str()?;
        (gated_write(subject) == Some(action)).then(|| ApprovedWrite {
            action: action.to_string(),
            input: row["input"].clone(),
            reviewed: row["reviewed"].as_str().map(str::to_string),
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

/// The requests still waiting under one subject: each one's id and what it was
/// asked with. For the module whose subject it is, to say where one belongs.
pub async fn waiting_under(
    handle: &Handle,
    subject: &str,
) -> Result<Vec<(String, serde_json::Value)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, input FROM approval_request
             WHERE state = 'pending' AND subject = $subject",
        )
        .bind(("subject", subject.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(found
        .into_iter()
        .filter_map(|row| Some((row["id"].as_str()?.to_string(), row["input"].clone())))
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
