use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;

use super::gated_write;
use crate::db::Handle;
use crate::error::{AppError, Result};

/// One step, and the request it belongs to.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
// The database reads by the Rust names and the wire writes camel case, which is
// the product's rule everywhere else. `SurrealValue` is not serde, so the two
// do not collide.
#[serde(rename_all = "camelCase")]
pub struct Waiting {
    pub id: String,
    pub request: String,
    pub position: i64,
    pub needs_role: String,
    pub subject: String,
    pub about: Option<String>,
    pub amount: Option<Decimal>,
    pub action: String,
    pub requested_by: String,
    // For the deciding call alone. Never part of a waiting card or audit before-image.
    #[serde(skip)]
    pub(crate) askers: Vec<String>,
    #[serde(skip)]
    pub(crate) approval_chain: Vec<String>,
    #[serde(skip)]
    pub(crate) unknown_origin: bool,
    /// The company the request belongs to.
    pub company: String,
}

/// What one step is waiting on, with the request's own details beside it.
pub async fn waiting_on(handle: &Handle, step: &str) -> Result<Waiting> {
    let (every, mine, here) = companies_here(handle);
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(request) AS request, position, needs_role,
                    request.subject AS subject, request.about AS about,
                    request.amount AS amount, request.action AS action,
                    record::id(request.requested_by) AS requested_by,
                    IF $every OR (record::id(request.company ?? company:the) IN $mine
                        AND (string::starts_with(request.subject, 'action:') = false
                             OR record::id(request.company ?? company:the) = $here))
                    THEN array::concat(array::concat(request.asked_before ?? request.recovered_askers ?? [],
                        IF request.on_delivery = true THEN [] ELSE [request.requested_by] END), fn::prior_signers(request))
                        .map(|$one| record::id($one))
                    ELSE [] END AS askers,
                    IF $every OR record::id(request.company ?? company:the) IN $mine
                    THEN fn::approval_chain(request) ELSE [] END AS approval_chain,
                    request.unknown_origin ?? false AS unknown_origin,
                    record::id(request.company ?? type::record('company', 'the')) AS company
             FROM type::record('approval_step', $step)",
        )
        .bind(("every", every))
        .bind(("mine", mine))
        .bind(("here", here))
        .bind(("step", step.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("approvals.no_such_step").on_field("step"))
}

#[derive(Debug, Clone, Default, serde::Deserialize, SurrealValue)]
struct Options {
    allowed: bool,
    missing: Option<String>,
    alternatives: Option<Vec<String>>,
}

/// One line of somebody's inbox.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    #[serde(skip)]
    pub action: String,
    /// The step to decide.
    pub id: String,
    pub request: String,
    pub subject: String,
    pub about: Option<String>,
    // A policy's input may be money, a percentage or a quantity. Only
    // the document read knows whether it is visible and in what unit.
    #[serde(skip_serializing)]
    pub amount: Option<Decimal>,
    pub needs_role: String,
    /// Who asked, so that a person can see at a glance why this is theirs.
    pub requested_by: String,
    #[serde(skip)]
    requester: bool,
    #[serde(skip)]
    personal: bool,
    #[serde(skip)]
    prior: Vec<String>,
    #[serde(skip)]
    on_delivery: bool,
    #[serde(skip)]
    unknown_origin: bool,
    #[serde(skip)]
    visitor: Option<String>,
    #[serde(skip)]
    legacy: bool,
    #[serde(skip)]
    options: Options,
    pub state: String,
    /// Who took the record back or cancelled it, where that ended the request.
    pub taken_back_by: Option<String>,
    pub reason: String,
    pub resolved_at: Option<chrono::DateTime<chrono::Utc>>,
    pub requested_at: chrono::DateTime<chrono::Utc>,
}

const PREPARE: &str = "LET $roster = fn::approval_roster();
    LET $authority = fn::viewer_authority($roster, type::record('app_user', $person));";

/// What an inbox line selects, in one place, because three readers ask the same
/// question: the screen's page, the dashboard's count, and the whole list the
/// count is still taken from.
const PENDING_FIELDS: &str = "record::id(id) AS id,
     record::id(request) AS request,
     request.action AS action,
     (request.automated != true AND request.on_delivery != true
        AND request.requested_by = type::record('app_user', $person)) AS requester,
     (type::record('app_user', $person) IN fn::behind(request)) AS personal,
     request.subject AS subject,
     request.about AS about,
     request.amount AS amount,
     needs_role,
     fn::named(request.requested_by) ?? 'identity.state.deleted' AS requested_by,
     (request.asked_before ?? request.recovered_askers ?? []).map(|$one| fn::named($one) ?? 'identity.state.deleted') AS prior,
     request.on_delivery ?? false AS on_delivery,
     request.unknown_origin ?? false AS unknown_origin,
     IF request.triggered_by = 'portal:' THEN 'identity.role.customer'
        ELSE IF request.triggered_by = 'guest:' THEN 'approvals.guest'
        ELSE IF request.triggered_by = 'public' THEN 'approvals.visitor' ELSE NONE END AS visitor,
     (request.automated = NONE) AS legacy,
     fn::approval_card(request, id, type::record('app_user', $person), $roster) AS options,
     IF taken_back_as != NONE THEN taken_back_as ELSE IF decision = 'rejected' AND decided_by IN fn::behind(request)
        THEN 'withdrawn' ELSE request.state END AS state,
     IF taken_back_as != NONE THEN fn::named(decided_by) ?? 'identity.state.deleted'
        ELSE NONE END AS taken_back_by,
     { LET $asked = $this.request; array::join((SELECT VALUE reason FROM approval_step
         WHERE request = $asked AND decision != NONE AND reason != NONE
         ORDER BY position), ' · ') } AS reason,
     request.resolved_at AS resolved_at,
     request.created_at AS requested_at";

/// What `WAITING` compares a request's company with: whether the caller sees
/// every company, the companies they are in, and the one they are working in.
fn companies_here(handle: &Handle) -> (bool, Vec<String>, String) {
    let (every, mine) = crate::company::bound(handle);
    let here = handle.company_scope().current.unwrap_or_default();
    (every, mine, here)
}

/// Whether the caller's companies let them decide this request (specs 189,
/// 199): it belongs to one of theirs. A write gated as itself runs as the
/// person who approves it, in the company they are working in, so that one is
/// decided there alone, as a proposal is (`proposal.rs`).
pub(super) fn of_their_companies(handle: &Handle, asked: &Waiting) -> bool {
    let (every, mine, here) = companies_here(handle);
    every
        || (mine.contains(&asked.company)
            && (gated_write(&asked.subject).is_none() || asked.company == here))
}

/// What makes a step this person's to decide right now. Bind `$every`, `$mine`
/// and `$here` from [`companies_here`].
///
/// The schema selects the current step and checks every remaining role.
const COMPANY: &str = "($every = true
          OR (record::id(request.company ?? type::record('company', 'the')) IN $mine
              AND (string::starts_with(request.subject, 'action:') = false
                   OR record::id(request.company ?? type::record('company', 'the')) = $here)))";
const OPEN: &str = "decision = NONE AND request.state = 'pending'
     AND type::record('app_user', $person) IN fn::step_choices(request, id, true, $authority).choices.person";

// Direct requests are counted separately. Their cards use the same
// company and refusal checks as every inbox row.
const INBOX: &str = "(request.automated = true OR request.on_delivery = true
    OR record::id(request.requested_by) != $person OR fn::continuing_approval($person, request.approval_chain ?? []))";

/// How many requests this person asked for that nobody has decided yet.
pub async fn pending_asked_by(handle: &Handle, person: &str) -> Result<usize> {
    let mut response = handle
        .conn()
        .query(
            "RETURN count(SELECT id FROM approval_request
                 WHERE requested_by = type::record('app_user', $person) AND state = 'pending')",
        )
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    let n: Option<usize> = response.take(0).map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

/// One page of what this person could decide right now, oldest first.
///
/// The screen's own read. It was a `SELECT` with no `LIMIT` and an `ActionDef`
/// that threw the caller's page away, on a surface that is a whole screen — so
/// opening "what waits for me" shipped every undecided step in the workspace,
/// every time, and the client had no way to ask for less or for more
/// (`docs/module-contract.md` rule 4).
///
/// **By the step's own id**, which is creation order because `ask` writes a
/// sortable one (ADR 0007) — the same key `notification` pages by. Not by
/// `requested_at`: that column is the *request's* `created_at` under an alias,
/// and a cursor condition is a `WHERE`, where an alias of the projection does
/// not exist. Ordering by one column and comparing the cursor against another
/// name for it is how a list quietly returns its first page for ever; this one
/// did, until a walk of the whole inbox two rows at a time came back with one.
pub async fn inbox_page(
    handle: &Handle,
    person: &str,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Pending>> {
    filtered_page(handle, person, page, false).await
}

async fn filtered_page(
    handle: &Handle,
    person: &str,
    page: &crate::page::Page,
    descriptions: bool,
) -> Result<crate::page::Listing<Pending>> {
    let mut filter = vec![INBOX, COMPANY, OPEN];
    if page.searched().is_some() {
        // The two searches are disjoint. A match on both a requester and
        // the document should be offered only once.
        filter.push(
            "(fn::fold_key(request.requested_by.email ?? '') CONTAINS fn::fold_key($query) \
             OR fn::fold_key(request.subject) CONTAINS fn::fold_key($query)) != $descriptions",
        );
    }
    let (every, mine, here) = companies_here(handle);
    let mut binds = vec![
        ("person", serde_json::Value::String(person.to_string())),
        ("every", serde_json::Value::Bool(every)),
        ("mine", serde_json::Value::from(mine)),
        ("here", serde_json::Value::String(here)),
    ];
    if page.searched().is_some() {
        binds.push(("descriptions", descriptions.into()));
    }
    binds.extend(page.query_binds());
    crate::page::read_prepared(
        handle,
        crate::page::Source {
            table: "approval_step",
            fields: PENDING_FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        PREPARE,
        |row: &Pending| crate::page::Cursor::by_id(row.id.clone()),
    )
    .await
}

/// How many steps are waiting for this person.
///
/// The number the dashboard shows. It is a count in the database rather than
/// the length of a list that travelled: `shell::metrics` read the whole inbox
/// on every dashboard load to print one integer.
pub async fn waiting_for(handle: &Handle, person: &str) -> Result<usize> {
    let (every, mine, here) = companies_here(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN {{ {PREPARE} RETURN count(SELECT id FROM approval_step WHERE {INBOX} AND {COMPANY} AND {OPEN}); }}"
        ))
        .bind(("every", every))
        .bind(("mine", mine))
        .bind(("here", here))
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    let n: Option<usize> = response.take(0).map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

/// The whole of what this person could decide, unpaged.
///
/// Nothing a person opens reads through this any more — the screen takes
/// `inbox_page` and the dashboard's number takes `waiting_for`. It is still
/// here because `shell::metrics` counts its length, and a list that grows with
/// use has no business being read for a count: that call is a one-line change
/// to `waiting_for`, and this goes with it.
pub async fn inbox(handle: &Handle, person: &str) -> Result<Vec<Pending>> {
    let (every, mine, here) = companies_here(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN {{ {PREPARE} RETURN SELECT {PENDING_FIELDS} FROM approval_step
             WHERE {INBOX} AND {COMPANY} AND {OPEN}
             ORDER BY id ASC; }}"
        ))
        .bind(("every", every))
        .bind(("mine", mine))
        .bind(("here", here))
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The role is the first step still open, including after a partial decision.
pub async fn current_role(handle: &Handle, request: &str) -> Result<Option<String>> {
    let rows: Vec<serde_json::Value> = handle.conn().query(
        "SELECT needs_role, position FROM approval_step WHERE request = type::record('approval_request', $id)
         AND decision = NONE AND request.state = 'pending' ORDER BY position LIMIT 1")
        .bind(("id", request.to_owned())).await?.take(0)?;
    Ok(rows
        .first()
        .and_then(|row| row["needs_role"].as_str())
        .map(str::to_owned))
}

// Only the last decided step represents a closed request.
const CLOSED: &str = "request.state IN ['approved', 'rejected']
    AND request.resolved_at >= time::now() - 30d AND decision != NONE
    AND id = { LET $asked = $this.request; (SELECT VALUE id FROM approval_step
              WHERE request = $asked AND decision != NONE ORDER BY position DESC LIMIT 1)[0] }";
const MINE: &str = "type::record('app_user', $person) IN fn::behind(request)";

/// Order the open and closed groups separately by the sortable step key.
/// The cursor records which group the reader reached.
pub(super) async fn mine(
    ctx: &crate::context::Ctx,
    page: crate::page::Page,
) -> Result<crate::page::Listing<serde_json::Value>> {
    use crate::page::{Cursor, Listing};
    let (every, mine, here) = companies_here(ctx.handle());
    let after = page.cursor.as_deref().map(Cursor::decode).transpose()?;
    let rows: Vec<Pending> = ctx
        .handle()
        .conn()
        .query(format!(
        "RETURN {{ {PREPARE} RETURN SELECT {PENDING_FIELDS}, (request.state = 'pending') AS active
          FROM approval_step WHERE {COMPANY} AND {MINE} AND (
            (({OPEN}) AND $closed = false AND ($after = '' OR record::id(id) < $after))
            OR (({CLOSED}) AND ($closed = false OR record::id(id) < $after)))
          ORDER BY active DESC, id DESC LIMIT $probe; }}"
    ))
        .bind(("person", ctx.actor().to_owned()))
        .bind(("every", every))
        .bind(("mine", mine))
        .bind(("here", here))
        .bind(("probe", page.probe()))
        .bind((
            "closed",
            after
                .as_ref()
                .is_some_and(|c| c.sort.as_deref() != Some("pending")),
        ))
        .bind(("after", after.map(|c| c.id).unwrap_or_default()))
        .await?
        .take(0)?;
    let listing = Listing::from_probe(rows, &page, |row| Cursor::at(&row.state, &row.id));
    let mut rows = Vec::new();
    for row in listing.rows {
        let mut item = shown(ctx, &row).await?;
        // Follow the request even if the next signature lands before opening.
        item["id"] = format!("mine:{}", row.request).into();
        rows.push(item);
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

pub(super) async fn card(ctx: &crate::context::Ctx, id: &str) -> Result<serde_json::Value> {
    let personal = id.strip_prefix("mine:");
    let id = personal.unwrap_or(id);
    let handle = ctx.handle();
    let (every, mine, here) = companies_here(handle);
    let rows: Vec<Pending> = handle.conn().query(format!(
        "RETURN {{ {PREPARE} RETURN SELECT {PENDING_FIELDS}, position FROM approval_step
         WHERE (request = type::record('approval_request', $id) OR id = type::record('approval_step', $id))
         AND {COMPANY} AND (({OPEN}) OR (({MINE}) AND ({CLOSED})))
         ORDER BY position LIMIT 1; }}"
    )).bind(("id",id.to_owned())).bind(("person",ctx.principal().user.clone()))
        .bind(("every",every)).bind(("mine",mine)).bind(("here",here)).await?.take(0)?;
    let row = rows
        .first()
        .ok_or_else(|| AppError::not_found("approvals.no_such_step"))?;
    let mut card = shown(ctx, row).await?;
    let open = row.state == "pending";
    let withdraw = row.requester || (personal.is_some() && row.personal);
    card["canWithdraw"] = (open && withdraw).into();
    card["canReject"] = (open && !withdraw).into();
    Ok(card)
}

/// Never use the policy threshold or the proposed input as display text.
/// A denied or missing source has the same fallback as an undeclared one.
async fn words(ctx: &crate::context::Ctx, row: &Pending) -> Option<String> {
    let registry = crate::registry::calling()?;
    let label = registry.approval_label(&row.action)?;
    let id = row.about.as_ref()?;
    let source = registry
        .call(ctx, &label.reads, serde_json::json!({"id": id}))
        .await
        .ok()?;
    let text = |field: &String| source[field].as_str().filter(|s| !s.is_empty());
    let mut parts: Vec<_> = label
        .fields
        .iter()
        .filter_map(text)
        .map(str::to_owned)
        .collect();
    if let Some([amount, currency]) = &label.money
        && let (Some(value), Some(unit)) = (text(amount), text(currency))
    {
        parts.push(format!("{value} {unit}"));
    }
    Some(parts.join(" · "))
}

async fn shown(ctx: &crate::context::Ctx, row: &Pending) -> Result<serde_json::Value> {
    let mut answer =
        serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))?;
    let words = words(ctx, row).await.unwrap_or_default();
    let say = |key: &str| crate::i18n::say(ctx.language(), key, &[]);
    let mut people = Vec::new();
    let direct = (!row.on_delivery).then_some(&row.requested_by);
    for name in row.prior.iter().chain(direct) {
        let name = match name.as_str() {
            "identity.the_machine" | "identity.a_script" => continue,
            "identity.a_visitor" if row.visitor.is_some() => continue,
            key if key.starts_with("identity.") && !key.contains('@') => say(key),
            _ => name.clone(),
        };
        if !people.contains(&name) {
            people.push(name);
        }
    }
    if let Some(visitor) = &row.visitor {
        people.push(say(visitor));
    }
    if row.unknown_origin || (row.legacy && people.is_empty()) {
        people.push(say("approvals.unknown_origin"));
    } else if people.is_empty() {
        people.push(say("approvals.automatic"));
    }
    let requested = people.join(", ");
    answer["requestedBy"] = requested.clone().into();
    answer["label"] = if words.is_empty() {
        requested
    } else {
        format!("{words} · {requested}")
    }
    .into();
    if let Some(key) = row.taken_back_by.as_deref()
        && key.starts_with("identity.")
        && !key.contains('@')
    {
        answer["takenBackBy"] = say(key).into();
    }
    if row.state != "pending" {
        answer["canApprove"] = false.into();
        answer["needsRole"] = serde_json::Value::Null;
        return Ok(answer);
    }
    answer["canApprove"] = row.options.allowed.into();
    let note = if let Some(role) = &row.options.missing {
        let role = say(&format!("identity.role.{role}"));
        Some(crate::i18n::say(
            ctx.language(),
            "approvals.missing_role",
            &[("role", &role)],
        ))
    } else if let Some(others) = &row.options.alternatives {
        Some(if others.is_empty() {
            say("approvals.only_decider")
        } else {
            crate::i18n::say(
                ctx.language(),
                "approvals.can_decide",
                &[("people", &others.join(", "))],
            )
        })
    } else {
        (!row.requester && !row.options.allowed).then(|| say("approvals.refuse_only"))
    };
    if let Some(note) = note {
        answer["label"] =
            format!("{} · {note}", answer["label"].as_str().unwrap_or_default()).into();
    }
    Ok(answer)
}

/// A description can only be searched after the viewer's read has hidden
/// restricted fields. A sparse search can return an empty page with a
/// continuation. Never perform more than 100 document reads per request.
pub(super) async fn display_page(
    ctx: &crate::context::Ctx,
    mut page: crate::page::Page,
) -> Result<crate::page::Listing<serde_json::Value>> {
    use crate::page::{Cursor, Listing};
    let person = &ctx.principal().user;
    let mut rows = Vec::with_capacity(page.limit() as usize);
    let Some(query) = page.searched().map(crate::i18n::fold_key) else {
        let listing = inbox_page(ctx.handle(), person, &page).await?;
        for row in &listing.rows {
            rows.push(shown(ctx, row).await?);
        }
        return Ok(Listing {
            rows,
            next_cursor: listing.next_cursor,
        });
    };

    const BUDGET: u32 = 100;
    const DESCRIPTIONS: &str = "descriptions:";
    // Keep the intermediate database pages out of the response sink and
    // release their row permits before requesting another page.
    let _nested = crate::page::enter_call();
    if let Some(after) = page
        .cursor
        .as_deref()
        .and_then(|c| c.strip_prefix(DESCRIPTIONS))
    {
        page.cursor = (!after.is_empty()).then(|| after.to_owned());
    } else {
        let direct = crate::page::Page {
            limit: Some(page.limit().min(BUDGET)),
            ..page.clone()
        };
        let listing = inbox_page(ctx.handle(), person, &direct).await?;
        for row in &listing.rows {
            rows.push(shown(ctx, row).await?);
        }
        if listing.next_cursor.is_some() || rows.len() == direct.limit() as usize {
            return Ok(Listing {
                rows,
                next_cursor: listing.next_cursor.or_else(|| Some(DESCRIPTIONS.into())),
            });
        }
        page.cursor = None;
    }
    let scan = crate::page::Page {
        limit: Some(BUDGET - rows.len() as u32),
        ..page.clone()
    };
    let listing = filtered_page(ctx.handle(), person, &scan, true).await?;
    for row in &listing.rows {
        let item = shown(ctx, row).await?;
        if crate::i18n::fold_key(item["label"].as_str().unwrap_or_default()).contains(&query) {
            rows.push(item);
            if rows.len() == page.probe() as usize {
                break;
            }
        }
    }
    let mut matches = Listing::from_probe(rows, &page, |item| {
        Cursor::by_id(item["id"].as_str().expect("a pending step has an id"))
    });
    matches.next_cursor = matches
        .next_cursor
        .or(listing.next_cursor)
        .map(|after| format!("{DESCRIPTIONS}{after}"));
    Ok(matches)
}
