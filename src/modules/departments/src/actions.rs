//! What a caller may do with a department.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::tidy;

use crate::model::{At, ById, Change, Filter, NewRecord, Record};

const FIELDS: &str = "record::id(id) AS id, code, name, description, archived, version";

pub async fn create(handle: &Handle, input: NewRecord) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('departments', $id)
             SET code = $code, name = $name, description = $description
             RETURN {FIELDS}"
        ))
        .bind(("id", ids::new_id()))
        // Sent as it was typed. The schema trims it and folds the case, so
        // there is one place that decides what a code looks like and every
        // write path — this one, an import, a seed — gets the same answer.
        .bind(("code", input.code))
        .bind(("name", input.name.trim().to_string()))
        .bind(("description", tidy(input.description)))
        .await
        .map_err(duplicate_code)?;
    let row: Option<Record> = response.take(0).map_err(duplicate_code)?;
    row.ok_or_else(|| AppError::internal("departments.not_created"))
}

/// One department by id, or `departments.not_found`.
///
/// Every write that names a row reads it first, because the audit entry needs
/// the row as it was: without a before-image the trail says what a field now is
/// and never what it was, which is no use to the person asking how something
/// came to be wrong.
pub async fn get(handle: &Handle, id: &str) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('departments', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("departments.not_found"))
}

/// Change what was named, and only what was named.
///
/// One statement, so the version check and the write it guards are one
/// transaction: `WHERE version = $version` and the `SET` cannot be separated by
/// somebody else's write. A `$set_*` flag per field carries the difference
/// between "the caller did not mention this" and "the caller cleared this" into
/// the database, where the row's own value is the fallback — which is why the
/// previous system's erasure (docs/invariants.md 505) cannot happen here even
/// by accident: there is no code path that writes a column nobody named.
pub async fn update(handle: &Handle, id: &str, change: Change) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('departments', $id)
             SET name = IF $set_name THEN $name ELSE name END,
                 description = IF $set_description THEN $description ELSE description END,
                 version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_name", change.name.is_some()))
        .bind((
            "name",
            change
                .name
                .map(|n| n.trim().to_string())
                .unwrap_or_default(),
        ))
        .bind(("set_description", change.description.is_some()))
        .bind(("description", tidy(change.description.flatten())))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| stale_or_gone(id))
}

/// Archive a department: the row stays, and stays in the unfiltered list.
///
/// A department that closes is on last year's employee records and on documents
/// nobody may rewrite, so there is no delete action here at all — not a delete
/// that refuses, an absence (docs/invariants.md 557).
pub async fn archive(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, true).await
}

/// The mirror of `archive`, for the department that reopens or the one somebody
/// archived by mistake. An archive nobody can undo is a delete with extra steps.
pub async fn restore(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, false).await
}

async fn set_archived(handle: &Handle, id: &str, version: i64, archived: bool) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('departments', $id)
             SET archived = $archived, version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("archived", archived))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| stale_or_gone(id))
}

/// Every list pages. The type says so, which is what stops a screen from
/// fetching a whole table the way the legacy panel did.
///
/// `include_archived` is off by default: a list is the departments a person can
/// still choose. An archived one is not gone, and the list that asks for it
/// still has it — which is the half of invariant 557 that matters, and what
/// `a_department_is_archived_rather_than_deleted_and_stays_in_the_unfiltered_list`
/// asserts.
pub async fn list(handle: &Handle, page: Page, include_archived: bool) -> Result<Listing<Record>> {
    // Through the platform's pager rather than a query of this module's own.
    // Sorted by `code`, which is what a person reading the list expects —
    // and the cursor follows the sort key, not the id, so a page boundary in the
    // middle of a run of equal values neither repeats a row nor loses one.
    // A literal, so the tenant-boundary scan can see everything that reaches
    // the query. The pager joins what is here with the cursor's own condition.
    let mut filter: Vec<&str> = Vec::new();
    if !include_archived {
        filter.push("archived = false");
    }
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by code or by name, in whatever case either was typed.
    if page.searched().is_some() {
        filter.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "departments",
            fields: FIELDS,
            order_by: "code",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        page.query_binds(),
        |row: &Record| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

/// A second department with this code is the code box, not a form-wide
/// "this record already exists". The platform names the index; this is the
/// only index on the table, and it is the code.
fn duplicate_code(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.duplicate"
        && mapped.params.get("index").map(String::as_str) == Some("departments_code")
    {
        mapped.on_field("code")
    } else {
        mapped
    }
}

/// No row came back from a write that named one row. Either somebody else moved
/// the version first or the department is not there; the caller re-reads either
/// way, so one code says both.
fn stale_or_gone(id: &str) -> AppError {
    AppError::new("departments.stale")
        .with("id", id)
        .on_field("version")
}

/// What this module publishes. The registry turns each of these into an HTTP
/// endpoint, an entry in the API document, a tool an agent may call, and the
/// action name a button carries.
/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "departments.create",
        kind: "departments",
        id: "id",
    },
    SubjectDef {
        action: "departments.update",
        kind: "departments",
        id: "id",
    },
    SubjectDef {
        action: "departments.archive",
        kind: "departments",
        id: "id",
    },
    SubjectDef {
        action: "departments.restore",
        kind: "departments",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "departments.create",
            permission: "departments.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a department",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRecord =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let record = create(ctx.handle(), input).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "departments.list",
            permission: "departments.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of departments",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    let listing = list(ctx.handle(), page, filter.include_archived).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "departments.get",
            permission: "departments.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One department by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let record = get(ctx.handle(), &at.id).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "departments.update",
            permission: "departments.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a department's name or description",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = serde_json::from_value(input.clone())
                        .map_err(|err| AppError::bad_input(&err))?;
                    let change: Change =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = update(ctx.handle(), &at.id, change).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "departments.archive",
            permission: "departments.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a department without removing it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = archive(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "departments.restore",
            permission: "departments.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Reopen an archived department",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = restore(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            // A record named here is one every company shares.
            "departments.archive",
            "departments.create",
            "departments.restore",
            "departments.update",
        ],
    };
