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
    /// The company the request belongs to.
    pub company: String,
}

/// What one step is waiting on, with the request's own details beside it.
pub async fn waiting_on(handle: &Handle, step: &str) -> Result<Waiting> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(request) AS request, position, needs_role,
                    request.subject AS subject, request.about AS about,
                    request.amount AS amount, request.action AS action,
                    record::id(request.requested_by) AS requested_by,
                    record::id(request.company ?? type::record('company', 'the')) AS company
             FROM type::record('approval_step', $step)",
        )
        .bind(("step", step.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("approvals.no_such_step").on_field("step"))
}

/// One line of somebody's inbox.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    /// The step to decide.
    pub id: String,
    pub request: String,
    pub subject: String,
    pub about: Option<String>,
    pub amount: Option<Decimal>,
    pub needs_role: String,
    /// Who asked, so that a person can see at a glance why this is theirs.
    pub requested_by: String,
    pub requested_at: chrono::DateTime<chrono::Utc>,
}

/// What an inbox line selects, in one place, because three readers ask the same
/// question: the screen's page, the dashboard's count, and the whole list the
/// count is still taken from.
const PENDING_FIELDS: &str = "record::id(id) AS id,
     record::id(request) AS request,
     request.subject AS subject,
     request.about AS about,
     request.amount AS amount,
     needs_role,
     fn::named(request.requested_by) AS requested_by,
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
/// **Only what they could decide**, which is four conditions and not one: the
/// request belongs to a company of theirs ([`of_their_companies`]), the
/// step is the current one of a request that is still pending, their role — or
/// a role lent to them now, by somebody other than the asker (spec 025) — meets
/// or exceeds what it asks for, and they are not the person who asked
/// (`docs/invariants.md` 129). An inbox that listed anything else would be an
/// inbox of things somebody presses and is refused for — and the refusal would
/// be correct, which is the worst kind of screen.
///
/// The role filter is in the query rather than in Rust. The previous system
/// selected the rows and filtered them afterwards, which is the same answer and
/// a different amount of work travelling; it also meant the rule lived in two
/// places, and the one in the inbox was the one that could quietly disagree.
///
/// **The current step is asked for per row, with `$parent`.** It used to be a
/// `LET` holding one row per pending request and a `{ request, at } IN $current`
/// membership test: that reads the whole table into an array and then searches
/// the array once per row, which is quadratic, and a `LET` cannot go through
/// `page::read` — so the list it belonged to could not page at all.
/// `$parent.request` inside a sub-select **does** correlate with the row being
/// filtered, against the comment that used to stand here saying it does not.
/// But read there it reads the whole table on SurrealDB 3.3.4, so the row's
/// fields are copied into parameters first, `{ LET $request = $this.request;
/// … }` (spec 138).
///
/// `position = 0 OR` is not an optimisation somebody can take out. It says the
/// same thing — an undecided step at position 0 is the lowest undecided
/// position of its request, because there is nothing below 0 — and it is what
/// keeps the sub-select from running for the one-step requests that are nearly
/// all of them. Measured on surrealdb 3.2.4 (memory engine, the development machine), pending
/// steps against the whole list, a page of fifty, and the dashboard's count:
///
/// | steps | old, whole | this, whole | this, a page | this, counted |
/// |---|---|---|---|---|
/// | 1,000 | 200 ms | 13 ms | 1.0 ms | 13 ms |
/// | 2,000 | 764 ms | 27 ms | 1.1 ms | 26 ms |
/// | 3,000 | 1,707 ms | 41 ms | 1.1 ms | 39 ms |
///
/// Without the short circuit the same sub-select costs 891 ms, 3.6 s and 8.0 s
/// for the whole list: a per-row correlated read is only cheap while something
/// keeps it from being per row.
const WAITING: &str = "decision = NONE
     AND request.state = 'pending'
     AND request.requested_by != type::record('app_user', $person)
     AND ($every = true
          OR (record::id(request.company ?? type::record('company', 'the')) IN $mine
              AND (string::starts_with(request.subject, 'action:') = false
                   OR record::id(request.company ?? type::record('company', 'the')) = $here)))
     AND (fn::role_rank(needs_role)
              <= fn::role_rank((SELECT * FROM type::record('app_user', $person))[0].role)
          OR { LET $requested_by = $this.request.requested_by;
               LET $needs_role = $this.needs_role;
               LET $company = $this.request.company ?? type::record('company', 'the');
               (SELECT VALUE id FROM approval_delegation
                WHERE delegate = type::record('app_user', $person) AND ended_at = NONE
                      AND starts_at <= time::now() AND ends_at > time::now()
                      AND lender != $requested_by
                      AND lender.state NOT IN ['disabled', 'deleted']
                      AND fn::in_company(lender, $company)
                      AND fn::role_rank(lender.role) >= fn::role_rank($needs_role))[0] != NONE })
     AND (position = 0
          OR position = { LET $request = $this.request;
                          (SELECT VALUE math::min(position) FROM approval_step
                           WHERE request = $request AND decision = NONE GROUP ALL)[0] })";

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
    let mut filter = vec![WAITING];
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by who asked, or by what they asked about.
    if page.searched().is_some() {
        filter.push(
            "fn::fold_key(request.requested_by.email ?? '') CONTAINS fn::fold_key($query) \
             OR fn::fold_key(request.subject) CONTAINS fn::fold_key($query)",
        );
    }
    let (every, mine, here) = companies_here(handle);
    let mut binds = vec![
        ("person", serde_json::Value::String(person.to_string())),
        ("every", serde_json::Value::Bool(every)),
        ("mine", serde_json::Value::from(mine)),
        ("here", serde_json::Value::String(here)),
    ];
    binds.extend(page.query_binds());
    crate::page::read(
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
            "RETURN count(SELECT id FROM approval_step WHERE {WAITING})"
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
            "SELECT {PENDING_FIELDS} FROM approval_step
             WHERE {WAITING}
             ORDER BY id ASC"
        ))
        .bind(("every", every))
        .bind(("mine", mine))
        .bind(("here", here))
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
