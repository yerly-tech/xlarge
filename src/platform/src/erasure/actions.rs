use surrealdb::types::SurrealValue;

use super::sweep::{due, retention, set_retention, sweep};
use super::work::{BUILD, Build, DONE, Reason, Target, ask, catalog, which};

// ────────────────────────────── the actions ──────────────────────────────

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskInput {
    id: String,
    #[serde(default)]
    kind: Option<String>,
    reason: Reason,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RetentionInput {
    kind: String,
    // A screen's number box sends what was typed, as text.
    #[serde(deserialize_with = "crate::wire::whole")]
    years: i64,
}

fn out<T: serde::Serialize>(value: &T) -> crate::error::Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| crate::error::AppError::internal("action.bad_output"))
}

/// One request, as the erasure screen lists it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    pub id: String,
    pub about: Option<String>,
    pub state: String,
    pub reason: Option<String>,
    pub records: i64,
    pub requested_by: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// One entry of the log, as the erasure screen lists it: never a value.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub number: i64,
    pub at: chrono::DateTime<chrono::Utc>,
    pub kind: String,
    pub record: String,
    pub fields: Vec<String>,
    pub reason: String,
    pub requested_by: Option<String>,
    pub decided_by: Option<String>,
    pub controller: String,
}

/// Read one erasure subject for a module reacting to `erasure.done`. The
/// platform owns the log table; subscribers use this contract, never its SQL.
pub async fn entry(handle: &crate::db::Handle, id: &str) -> crate::error::Result<Option<Entry>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, number, at, kind, record, fields, reason,
                    record::id(requested_by) AS requested_by,
                    record::id(decided_by) AS decided_by, controller
             FROM ONLY type::record('erasure_log', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(crate::error::AppError::from)?;
    response.take(0).map_err(crate::error::AppError::from)
}

/// The erasure actions: asking, the two lists, the retention years and the
/// monthly job. The work an approved request runs is not one of them; it is
/// an effect (`effect`), and only a decision runs it.
pub fn definitions(build: Build) -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    let _ = BUILD.set(build);
    vec![
        ActionDef {
            name: "erasure.ask",
            // The owner's: the company decides an erasure (the data controller),
            // and a second person says yes to it.
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Ask for one record's personal fields to be erased; a second person decides",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AskInput = crate::wire::read(input)?;
                    let catalog = catalog()?;
                    let personal =
                        which(ctx.handle(), catalog, &asked.id, asked.kind.as_deref()).await?;
                    let target = Target {
                        table: personal.table.clone(),
                        id: asked.id.clone(),
                        fields: catalog.fields_erased(personal),
                    };
                    let request = ask(&ctx, vec![target], asked.reason).await?;
                    Ok(serde_json::json!({
                        "request": request,
                        "kind": personal.table,
                        "id": asked.id,
                        "reason": asked.reason,
                    }))
                })
            },
        },
        ActionDef {
            name: "erasure.requests",
            // The owner's and the managers': who asked for whom to be
            // forgotten is not everybody's business (`admin` is those two).
            permission: "erasure.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Erasure requests, newest first: waiting, approved and refused",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: crate::page::Page = crate::wire::read(input)?;
                    let listing = crate::page::read(
                        ctx.handle(),
                        crate::page::Source {
                            table: "approval_request",
                            fields: "record::id(id) AS id, about, state, input.reason AS reason,
                                     array::len(input.targets ?? []) AS records,
                                     requested_by.email AS requested_by, created_at",
                            order_by: "created_at",
                            sort_key: crate::page::SortKey::Time,
                            newest_first: true,
                            filter: &["subject = 'erasure.request'"],
                        },
                        &page,
                        Vec::new(),
                        |row: &Asked| {
                            crate::page::Cursor::at(row.created_at.to_rfc3339(), row.id.clone())
                        },
                    )
                    .await?;
                    out(&listing)
                })
            },
        },
        ActionDef {
            name: "erasure.log",
            permission: "erasure.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What was erased, newest first: when, which record, which fields, who asked and who decided",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: crate::page::Page = crate::wire::read(input)?;
                    let mut listing = crate::page::read(
                        ctx.handle(),
                        crate::page::Source {
                            table: "erasure_log",
                            fields: "record::id(id) AS id, number, at, kind, record, fields,
                                     reason, requested_by.email AS requested_by,
                                     decided_by.email AS decided_by, controller",
                            order_by: "id",
                            sort_key: crate::page::SortKey::Id,
                            newest_first: true,
                            filter: &[],
                        },
                        &page,
                        Vec::new(),
                        |row: &Entry| crate::page::Cursor::by_id(row.id.clone()),
                    )
                    .await?;
                    // The screen translates each field as an enum. Keep the
                    // individual custom keys in the ledger for restore only.
                    for row in &mut listing.rows {
                        let count = row.fields.len();
                        row.fields.retain(|field| !field.starts_with("custom:"));
                        if row.fields.len() != count {
                            row.fields.push("custom_fields".into());
                        }
                    }
                    out(&listing)
                })
            },
        },
        ActionDef {
            name: "erasure.retention",
            permission: "erasure.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "How many years this workspace keeps each kind of person",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&retention(ctx.handle(), catalog()?).await?) })
            },
        },
        ActionDef {
            name: "erasure.set_retention",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change how many years this workspace keeps one kind of person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let given: RetentionInput = crate::wire::read(input)?;
                    out(&set_retention(ctx.handle(), catalog()?, &given.kind, given.years).await?)
                })
            },
        },
        ActionDef {
            name: "erasure.due",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open one erasure request for every record past its time; a person decides it",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let found = due(&ctx, catalog()?).await?;
                    let answer = out(&found)?;
                    // A month with nothing past its time and nothing to copy
                    // wrote nothing, and says so to the chain.
                    if found.request.is_none() && found.swept.copied == 0 && found.swept.files == 0
                    {
                        return Ok(crate::registry::unchanged(answer));
                    }
                    Ok(answer)
                })
            },
        },
    ]
}

/// After every erasure: its log entry copied out of the workspace, and its
/// files removed. Nobody waits for it, and it is asked again if it fails.
pub fn subscribers() -> Vec<crate::event::SubscriberDef> {
    vec![crate::event::SubscriberDef {
        name: "erasure.sweep",
        event: DONE,
        summary: "Copy an erasure's log entry out of the workspace and remove its files",
        handler: |ctx, _event| Box::pin(async move { sweep(&ctx).await.map(|_| ()) }),
    }]
}
