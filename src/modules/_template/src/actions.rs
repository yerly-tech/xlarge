//! What a caller may do with a __KEY__.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{At, ById, Change, Filter, NewRecord, Record};

const FIELDS: &str = "record::id(id) AS id, name, archived, version";

pub async fn create(handle: &Handle, input: NewRecord) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('__KEY__', $id) SET name = $name RETURN {FIELDS}"
        ))
        .bind(("id", ids::new_id()))
        .bind(("name", input.name.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("__KEY__.not_created"))
}

/// One row by id, or `__KEY__.not_found`.
///
/// Every write that names a row reads it first, because the audit entry needs
/// the row as it was: without a before-image the trail says what a field now is
/// and never what it was, which is no use to the person asking how a number
/// went wrong.
pub async fn get(handle: &Handle, id: &str) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('__KEY__', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("__KEY__.not_found"))
}

/// Change what was named, and only what was named.
///
/// One statement, so the version check and the write it guards cannot come
/// apart: `WHERE version = $version` and the `SET` are one transaction. A
/// second `query()` call would be a second transaction, and a row can move
/// between two of them.
///
/// `IF $set_name THEN ... ELSE name END` is how a field nobody mentioned keeps
/// what it had: the row's own value is the fallback, so there is no code path
/// that writes a column nobody named.
pub async fn update(handle: &Handle, id: &str, change: Change) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('__KEY__', $id)
             SET name = IF $set_name THEN $name ELSE name END,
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
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| stale_or_gone(id))
}

/// Put one away. There is no delete action here at all — not one that refuses,
/// an absence — because anything another module or a printed document could
/// already point at outlives the day somebody stops using it.
pub async fn archive(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, true).await
}

/// The way back. An archive nobody can undo is a delete with extra steps.
pub async fn restore(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, false).await
}

async fn set_archived(
    handle: &Handle,
    id: &str,
    version: i64,
    archived: bool,
) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('__KEY__', $id)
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

/// No row came back from a write that named one row. Either somebody else moved
/// the version first or it is not there; the caller re-reads either way, so one
/// code says both.
fn stale_or_gone(id: &str) -> AppError {
    AppError::new("__KEY__.stale").with("id", id).on_field("version")
}

/// Every list pages. The type says so, which is what stops a screen from
/// fetching a whole table the way the legacy panel did.
///
/// `include_archived` is off by default: a list is what a person can still use.
pub async fn list(handle: &Handle, page: Page, include_archived: bool) -> Result<Listing<Record>> {
    // Through the platform's pager rather than a query of this module's own.
    // Sorted by `name`, which is what a person reading the list expects —
    // and the cursor follows the sort key, not the id, so a page boundary in the
    // middle of a run of equal values neither repeats a row nor loses one.
    // A literal, so the tenant-boundary scan can see everything that reaches
    // the query. The pager joins what is here with the cursor's own condition.
    let mut filter: Vec<&'static str> = Vec::new();
    if !include_archived {
        filter.push("archived = false");
    }
    // What somebody typed into the list's search box travels bound as `$query`
    // (spec 008). Both sides are folded, so a capital dotted I finds a small i.
    if page.searched().is_some() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "__KEY__",
            fields: FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        page.query_binds(),
        |row: &Record| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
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
        action: "__KEY__.create",
        kind: "__KEY__",
        id: "id",
    },
    SubjectDef {
        action: "__KEY__.update",
        kind: "__KEY__",
        id: "id",
    },
    SubjectDef {
        action: "__KEY__.archive",
        kind: "__KEY__",
        id: "id",
    },
    SubjectDef {
        action: "__KEY__.restore",
        kind: "__KEY__",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "__KEY__.create",
            permission: "__KEY__.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a __KEY__",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRecord = serde_json::from_value(input)
                        .map_err(|err| AppError::bad_input(&err))?;
                    let record = create(ctx.handle(), input).await?;
                    serde_json::to_value(record).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "__KEY__.list",
            permission: "__KEY__.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of __KEY__",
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
            name: "__KEY__.get",
            permission: "__KEY__.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One __KEY__ by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = serde_json::from_value(input)
                        .map_err(|err| AppError::bad_input(&err))?;
                    let record = get(ctx.handle(), &at.id).await?;
                    serde_json::to_value(record).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "__KEY__.update",
            permission: "__KEY__.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a __KEY__, at the version you read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = serde_json::from_value(input.clone())
                        .map_err(|err| AppError::bad_input(&err))?;
                    let change: Change = serde_json::from_value(input)
                        .map_err(|err| AppError::bad_input(&err))?;
                    // The row as it was, so the audit entry can say what
                    // changed and not only what it now is.
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = update(ctx.handle(), &at.id, change).await?;
                    serde_json::to_value(record).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "__KEY__.archive",
            permission: "__KEY__.write",
            kind: ActionKind::Write,
            // Archiving takes it out of every list, so a person is asked first
            // and an agent has to surface the question.
            confirm: true,
            script_safe: false,
            summary: "Put a __KEY__ away without deleting it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = serde_json::from_value(input)
                        .map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = archive(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(record).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "__KEY__.restore",
            permission: "__KEY__.write",
            kind: ActionKind::Write,
            // No confirm: putting something back is the undo, and asking twice
            // before an undo is what makes people stop reading the question.
            confirm: false,
            script_safe: false,
            summary: "Bring a __KEY__ back from the archive",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = serde_json::from_value(input)
                        .map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = restore(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(record).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
    ]
}

/// Whose managers approve a write the owner put behind a second person's yes.
/// A write that changes the row its `id` names, with a `SUBJECTS` line, needs
/// no line here. One that hangs its row on another record goes in `records`:
/// the action, the field that holds the parent's id, the parent's kind. One
/// that makes something new, on nothing, is the current company's.
pub const COMPANIES: xlarge_platform::registry::WriteCompanies = xlarge_platform::registry::WriteCompanies {
    lookups: &[],
    records: &[],
    current: &["__KEY__.create"],
};
