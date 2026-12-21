//! Controlled documents (spec 021).
//!
//! A document is registered with its file — an attachment of the platform's,
//! uploaded first and tied to the document — and/or a reference, and takes its
//! number from the `DOK-` series. What it says changes only by publishing a
//! new version, which keeps the one before exactly as it was
//! (docs/invariants.md 830); it is recalled once, with a reason, and then takes
//! no new version (842, 844). It is filed in folders (833–837, 854), handed to
//! people to read and acknowledged by each of them once (818, 824, 843), its
//! readers counted from the rows (820), and it may carry signature requests
//! (838, 848, 849) and a review date the managers are told about (179).

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::model::{
    At, Document, DocumentChange, DocumentFilter, DocumentRow, DocumentSummary, Filed, Filing,
    Folder, FolderChange, FolderRef, FolderRow, Handed, Handing, NewDocument, NewFolder,
    NewSignature, Person, Publishing, Reading, ReadingSummary, Recalling, Revision, Signature,
};

const SERIES: &str = "documents.document";

const FIELDS: &str = "record::id(id) AS id, number, title, category, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     note, reference, file, file_name, revision, <string> published_at AS published_at, \
     published_by.email AS published_by, state, \
     IF recalled_at = NONE THEN NONE ELSE <string> recalled_at END AS recalled_at, \
     IF recalled_by = NONE THEN NONE ELSE recalled_by.email END AS recalled_by, \
     recall_reason, review_on, version";

const REVISION_FIELDS: &str = "record::id(id) AS id, record::id(document) AS document, revision, \
     title, reference, file, file_name, <string> published_at AS published_at, \
     published_by.email AS published_by, <string> replaced_at AS replaced_at, \
     file != NONE AS has_file";

const READING_FIELDS: &str = "record::id(id) AS id, record::id(document) AS document, \
     document.number AS number, document.title AS title, revision, person.email AS person, \
     '' AS name, <string> handed_at AS handed_at, \
     IF acknowledged_at = NONE THEN NONE ELSE <string> acknowledged_at END AS acknowledged_at, \
     acknowledged_at != NONE AS acknowledged";

const SIGNATURE_FIELDS: &str = "record::id(id) AS id, record::id(document) AS document, \
     document.number AS number, document.title AS title, signer_name, signer_email, state, \
     IF decided_at = NONE THEN NONE ELSE <string> decided_at END AS decided_at, \
     <string> requested_at AS requested_at, version, state = 'pending' AS pending";

const FOLDER_FIELDS: &str = "record::id(id) AS id, name, \
     IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent, \
     IF parent = NONE THEN NONE ELSE parent.name END AS parent_name, version";

pub(crate) fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub(crate) fn a_day(text: &str, field: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("documents.not_a_day").on_field(field))
}

pub(crate) async fn partner_named(handle: &Handle, id: &str) -> Result<String> {
    if xlarge_module_partners::published::kind_of(handle, id.trim())
        .await?
        .is_none()
    {
        return Err(AppError::not_found("documents.no_such_partner").on_field("partner"));
    }
    Ok(id.trim().to_string())
}

/// An attachment that exists and stands alone or is already this document's,
/// tied to the document it now holds.
async fn file_named(handle: &Handle, id: &str) -> Result<xlarge_platform::files::Attachment> {
    let found = xlarge_platform::files::get(handle, id.trim())
        .await
        .map_err(|_| AppError::not_found("documents.no_such_file").on_field("file"))?;
    if found.retention == "scratch" {
        return Err(AppError::new("documents.scratch_file").on_field("file"));
    }
    Ok(found)
}

/// Whether a document already holds this file: an inbound letter's file is
/// kept as one document, however many deliveries hand it over.
pub async fn holds_file(handle: &Handle, file: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM document WHERE file = $file ORDER BY id LIMIT 1")
        .bind(("file", file.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

async fn row(handle: &Handle, id: &str) -> Result<DocumentRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('document', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<DocumentRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("documents.no_such_document").on_field("id"))
}

fn summary_of(readings: &[Reading], revision: i64) -> ReadingSummary {
    let current: Vec<&Reading> = readings.iter().filter(|r| r.revision == revision).collect();
    let acknowledged = current.iter().filter(|r| r.acknowledged).count() as i64;
    ReadingSummary {
        handed: current.len() as i64,
        acknowledged,
        pending: current.len() as i64 - acknowledged,
    }
}

async fn names(handle: &Handle, readings: &mut [Reading]) {
    for reading in readings.iter_mut() {
        if let Ok(user) = xlarge_platform::identity::get_user(handle, &reading.person).await {
            reading.name = user.name;
        }
    }
}

/// A document, its history, its folders, its readers and its signatures.
pub async fn get(handle: &Handle, id: &str) -> Result<Document> {
    let row = row(handle, id).await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REVISION_FIELDS} FROM document_revision
                 WHERE document = type::record('document', $id) ORDER BY revision DESC;
             SELECT record::id(folder) AS id, folder.name AS name FROM document_in_folder
                 WHERE document = type::record('document', $id) ORDER BY name;
             SELECT {READING_FIELDS} FROM document_reading
                 WHERE document = type::record('document', $id) ORDER BY revision DESC, person;
             SELECT {SIGNATURE_FIELDS} FROM signature_request
                 WHERE document = type::record('document', $id) ORDER BY requested_at DESC;"
        ))
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let revisions: Vec<Revision> = response.take(0).map_err(AppError::from)?;
    let folders: Vec<FolderRef> = response.take(1).map_err(AppError::from)?;
    let mut readings: Vec<Reading> = response.take(2).map_err(AppError::from)?;
    let signatures: Vec<Signature> = response.take(3).map_err(AppError::from)?;
    names(handle, &mut readings).await;
    Ok(Document {
        reading: summary_of(&readings, row.revision),
        active: row.state == "active",
        has_file: row.file.is_some(),
        to_acknowledge: false,
        revisions,
        folders,
        readings,
        signatures,
        row,
    })
}

/// A document as the person asking sees it: whether they still have to
/// acknowledge the version in force.
pub async fn get_for(ctx: &Ctx, id: &str) -> Result<Document> {
    let mut found = get(ctx.handle(), id).await?;
    let me = &ctx.principal().email;
    found.to_acknowledge = found.active
        && found
            .readings
            .iter()
            .any(|r| r.revision == found.row.revision && &r.person == me && !r.acknowledged);
    Ok(found)
}

/// A page of documents, newest first, by number or title, by state, and the
/// ones in no folder (2026-10-03).
pub async fn list(
    handle: &Handle,
    page: Page,
    filter: DocumentFilter,
) -> Result<Listing<DocumentSummary>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.state).as_deref() {
        Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
        None => conditions.push("state = 'active'"),
    }
    if tidy(filter.filed).as_deref() == Some("none") {
        conditions.push(
            "{ LET $document = $this.id;
               count(SELECT id FROM document_in_folder WHERE document = $document) = 0 }",
        );
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "document",
            fields: "record::id(id) AS id, number, title, category, revision, state, review_on",
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &DocumentSummary| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// The documents in no folder: filed nowhere, or left so when their only
/// folder went (2026-10-03).
pub async fn unfiled(handle: &Handle, page: Page) -> Result<Listing<DocumentSummary>> {
    list(
        handle,
        page,
        DocumentFilter {
            state: Some("all".into()),
            filed: Some("none".into()),
        },
    )
    .await
}

async fn the_series(handle: &Handle, key: &str, prefix: &str) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: key.into(),
            prefix: prefix.into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

pub(crate) async fn numbered(ctx: &Ctx, key: &str, prefix: &str) -> Result<String> {
    the_series(ctx.handle(), key, prefix).await?;
    let period = series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone());
    series::taking(key, &period, "number")
}

/// A new document, at version one, numbered.
pub async fn register(ctx: &Ctx, input: NewDocument) -> Result<Document> {
    let handle = ctx.handle();
    let title =
        tidy(Some(input.title)).ok_or_else(|| AppError::new("field.required").on_field("title"))?;
    let partner = match tidy(input.partner) {
        Some(partner) => Some(partner_named(handle, &partner).await?),
        None => None,
    };
    let file = match tidy(input.file) {
        Some(file) => Some(file_named(handle, &file).await?),
        None => None,
    };
    let review_on = match tidy(input.review_on) {
        Some(day) => Some(a_day(&day, "reviewOn")?),
        None => None,
    };
    let id = ids::new_id();
    let take = numbered(ctx, SERIES, "DOK-").await?;
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('document', $id) SET number = $number, title = $title,
                 category = $category ?? NONE,
                 partner = IF ($partner ?? NONE) = NONE THEN NONE
                           ELSE type::record('partner', $partner) END,
                 note = $note ?? NONE, reference = $reference ?? NONE,
                 file = $file ?? NONE, file_name = $file_name ?? NONE,
                 review_on = $review_on ?? NONE,
                 published_by = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("title", title)
        .bind("category", tidy(input.category))
        .bind("partner", partner)
        .bind("note", tidy(input.note))
        .bind("reference", tidy(input.reference))
        .bind("file", file.as_ref().map(|found| found.id.clone()))
        .bind("file_name", file.as_ref().map(|found| found.name.clone()))
        .bind("review_on", review_on)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    if let Some(found) = &file {
        xlarge_platform::files::set_about(handle, &found.id, Some(&format!("document:{id}")))
            .await?;
    }
    get(handle, &id).await
}

fn stale(found: &DocumentRow, version: i64) -> Result<()> {
    if found.version != version {
        return Err(AppError::conflict("documents.stale").on_field("version"));
    }
    Ok(())
}

/// Its category, partner, note or review date corrected: what it says stays.
pub async fn update(ctx: &Ctx, change: DocumentChange) -> Result<Document> {
    let handle = ctx.handle();
    let found = row(handle, &change.id).await?;
    stale(&found, change.version)?;
    if found.state != "active" {
        return Err(AppError::new("documents.recalled").on_field("state"));
    }
    let partner = match change.partner.clone().map(tidy) {
        Some(Some(partner)) => Some(Some(partner_named(handle, &partner).await?)),
        Some(None) => Some(None),
        None => None,
    };
    let review_on = match change.review_on.clone().map(tidy) {
        Some(Some(day)) => Some(Some(a_day(&day, "reviewOn")?)),
        Some(None) => Some(None),
        None => None,
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('document', $id) SET
                 category = IF $set_category THEN $category ?? NONE ELSE category END,
                 partner = IF $set_partner = false THEN partner
                           ELSE IF ($partner ?? NONE) = NONE THEN NONE
                           ELSE type::record('partner', $partner) END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 review_on = IF $set_review THEN $review_on ?? NONE ELSE review_on END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"documents.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("set_category", change.category.is_some())
        .bind("category", tidy(change.category.flatten()))
        .bind("set_partner", partner.is_some())
        .bind("partner", partner.flatten())
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("set_review", review_on.is_some())
        .bind("review_on", review_on.flatten())
        .run()
        .await?;
    get(handle, &found.id).await
}

/// A new version: the one in force goes into the history exactly as it was,
/// and the document says what it says now (830). Not for a recalled one (844).
pub async fn publish(ctx: &Ctx, input: Publishing) -> Result<Document> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    stale(&found, input.version)?;
    if found.state != "active" {
        return Err(AppError::new("documents.recalled").on_field("state"));
    }
    // Left out: keep what is in force. Named, including a blank or null: that
    // is the new value, and a blank clears it. A version still has to say
    // something, either by naming a file or a reference or by keeping one.
    let title = tidy(input.title).unwrap_or_else(|| found.title.clone());
    let reference = match input.reference.clone().map(tidy) {
        None => found.reference.clone(),
        Some(value) => value,
    };
    let (file_id, file_name, attached) = match input.file.clone().map(tidy) {
        None => (found.file.clone(), found.file_name.clone(), None),
        Some(None) => (None, None, None),
        Some(Some(id)) => {
            let attached = file_named(handle, &id).await?;
            (
                Some(attached.id.clone()),
                Some(attached.name.clone()),
                Some(attached.id),
            )
        }
    };
    let named = input.file.is_some() || input.reference.is_some();
    if !named || (file_id.is_none() && reference.is_none()) {
        return Err(AppError::new("documents.version_says_nothing").on_field("file"));
    }
    handle
        .guarded(
            "LET $document = type::record('document', $id);
             CREATE document_revision SET document = $document, revision = $document.revision,
                 title = $document.title, reference = $document.reference,
                 file = $document.file, file_name = $document.file_name,
                 published_at = $document.published_at, published_by = $document.published_by;
             UPDATE $document SET title = $title, reference = $reference ?? NONE,
                 file = $file ?? NONE, file_name = $file_name ?? NONE,
                 revision = revision + 1, published_at = time::now(),
                 published_by = type::record('app_user', $by), version = version + 1
             WHERE version = $version;",
        )
        .bind("id", found.id.clone())
        .bind("version", input.version)
        .bind("title", title)
        .bind("reference", reference)
        .bind("file", file_id)
        .bind("file_name", file_name)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    if let Some(attached) = attached {
        xlarge_platform::files::set_about(
            handle,
            &attached,
            Some(&format!("document:{}", found.id)),
        )
        .await?;
    }
    get(handle, &found.id).await
}

/// Recalled once, with a reason (842); nothing about it moves after.
pub async fn recall(ctx: &Ctx, input: Recalling) -> Result<Document> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    stale(&found, input.version)?;
    if found.state != "active" {
        return Err(AppError::new("documents.recalled").on_field("state"));
    }
    let reason = tidy(input.recall_reason)
        .ok_or_else(|| AppError::new("documents.recall_needs_a_reason").on_field("recallReason"))?;
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('document', $id) SET state = 'recalled',
                 recalled_at = time::now(), recalled_by = type::record('app_user', $by),
                 recall_reason = $reason, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"documents.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("version", input.version)
        .bind("by", ctx.principal().user.clone())
        .bind("reason", reason)
        .run()
        .await?;
    get(handle, &found.id).await
}

/// The file of the version in force, for its download.
pub async fn file_of(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let found = get(handle, id).await?;
    let file = found
        .row
        .file
        .clone()
        .ok_or_else(|| AppError::not_found("documents.no_file").on_field("id"))?;
    Ok(serde_json::json!({
        "rows": found.revisions,
        "printed": { "file": file },
    }))
}

/// One earlier version, and its file for its download.
pub async fn revision(handle: &Handle, id: &str) -> Result<Revision> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REVISION_FIELDS} FROM type::record('document_revision', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Revision> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("documents.no_such_revision").on_field("id"))
}

pub async fn revision_file(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let found = revision(handle, id).await?;
    let file = found
        .file
        .clone()
        .ok_or_else(|| AppError::not_found("documents.no_file").on_field("id"))?;
    Ok(serde_json::json!({ "rows": [found], "printed": { "file": file } }))
}

// ─────────────────────────── folders ───────────────────────────

async fn folder_row(handle: &Handle, id: &str) -> Result<FolderRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FOLDER_FIELDS} FROM type::record('document_folder', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<FolderRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("documents.no_such_folder").on_field("folder"))
}

/// Every folder, by name, with its parent.
pub async fn folders(handle: &Handle, page: &Page) -> Result<Listing<FolderRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FOLDER_FIELDS} FROM document_folder ORDER BY name LIMIT 1000"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<FolderRow> = response.take(0).map_err(AppError::from)?;
    let wanted = page.searched().map(xlarge_platform::import::fold);
    Ok(Listing {
        rows: rows
            .into_iter()
            .filter(|row| {
                wanted
                    .as_deref()
                    .is_none_or(|wanted| xlarge_platform::import::fold(&row.name).contains(wanted))
            })
            .collect(),
        next_cursor: None,
    })
}

/// A folder, its documents and the folders under it.
pub async fn folder(handle: &Handle, id: &str) -> Result<Folder> {
    let row = folder_row(handle, id).await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(document) AS id, document.number AS number,
                    document.title AS title, document.category AS category,
                    document.revision AS revision, document.state AS state,
                    document.review_on AS review_on
                 FROM document_in_folder
                 WHERE folder = type::record('document_folder', $id) ORDER BY number;
             SELECT {FOLDER_FIELDS} FROM document_folder
                 WHERE parent = type::record('document_folder', $id) ORDER BY name;"
        ))
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let documents: Vec<DocumentSummary> = response.take(0).map_err(AppError::from)?;
    let folders: Vec<FolderRow> = response.take(1).map_err(AppError::from)?;
    Ok(Folder {
        row,
        documents,
        folders,
    })
}

/// The row every change of parent writes, created before two moves can race
/// on making it (idiom 10). Idempotent: a second grant leaves the one row.
pub async fn ensure_folder_lock(handle: &Handle) -> Result<usize> {
    handle
        .guarded("UPSERT document_folder_lock:only SET at = time::now();")
        .run()
        .await?;
    Ok(1)
}

pub async fn add_folder(ctx: &Ctx, input: NewFolder) -> Result<FolderRow> {
    let handle = ctx.handle();
    let name =
        tidy(Some(input.name)).ok_or_else(|| AppError::new("field.required").on_field("name"))?;
    let parent = match tidy(input.parent) {
        Some(parent) => Some(
            folder_row(handle, &parent)
                .await
                .map_err(|err| err.on_field("parent"))?
                .id,
        ),
        None => None,
    };
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('document_folder', $id) SET name = $name,
                 parent = IF ($parent ?? NONE) = NONE THEN NONE
                          ELSE type::record('document_folder', $parent) END;",
        )
        .bind("id", id.clone())
        .bind("name", name)
        .bind("parent", parent)
        .run()
        .await?;
    folder_row(handle, &id).await
}

pub async fn update_folder(ctx: &Ctx, change: FolderChange) -> Result<FolderRow> {
    let handle = ctx.handle();
    let found = folder_row(handle, &change.id).await?;
    if found.version != change.version {
        return Err(AppError::conflict("documents.stale").on_field("version"));
    }
    let parent = match change.parent.clone().map(tidy) {
        Some(Some(parent)) => {
            let parent = folder_row(handle, &parent)
                .await
                .map_err(|err| err.on_field("parent"))?
                .id;
            // A cycle, including one two moves close together, is refused by
            // the schema inside this write (`document_folder_is_not_its_own_parent`).
            Some(Some(parent))
        }
        Some(None) => Some(None),
        None => None,
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('document_folder', $id) SET
                 name = $name ?? name,
                 parent = IF $set_parent = false THEN parent
                          ELSE IF ($parent ?? NONE) = NONE THEN NONE
                          ELSE type::record('document_folder', $parent) END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"documents.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("name", tidy(change.name))
        .bind("set_parent", parent.is_some())
        .bind("parent", parent.flatten())
        .run()
        .await?;
    folder_row(handle, &found.id).await
}

/// A folder goes: the folders under it move to the root (835), and a document
/// filed only there is left in no folder, never lost.
pub async fn delete_folder(ctx: &Ctx, at: At) -> Result<FolderRow> {
    let handle = ctx.handle();
    let found = folder_row(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("documents.stale").on_field("version"));
    }
    handle
        .guarded("DELETE type::record('document_folder', $id);")
        .bind("id", found.id.clone())
        .run()
        .await?;
    Ok(found)
}

async fn folders_of(handle: &Handle, document: &str) -> Result<Vec<FolderRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(folder) AS id, folder.name AS name FROM document_in_folder
             WHERE document = type::record('document', $id) ORDER BY name",
        )
        .bind(("id", document.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Filed in a folder that exists (836), once (854); the document itself is
/// not touched (833).
pub async fn file_into(ctx: &Ctx, input: Filing) -> Result<Filed> {
    let handle = ctx.handle();
    let document = row(handle, &input.id).await?;
    let folder = folder_row(handle, &input.folder).await?;
    let there = folders_of(handle, &document.id).await?;
    if !there.iter().any(|filed| filed.id == folder.id) {
        handle
            .guarded(
                "CREATE document_in_folder SET document = type::record('document', $document),
                     folder = type::record('document_folder', $folder);",
            )
            .bind("document", document.id.clone())
            .bind("folder", folder.id.clone())
            .run()
            .await?;
    }
    Ok(Filed {
        folders: folders_of(handle, &document.id).await?,
        id: document.id,
        folder: folder.id,
    })
}

/// Taken out of a folder; out of one it is not in, nothing happens (825).
pub async fn take_out(ctx: &Ctx, input: Filing) -> Result<Filed> {
    let handle = ctx.handle();
    let document = row(handle, &input.id).await?;
    handle
        .guarded(
            "DELETE document_in_folder WHERE document = type::record('document', $document)
                 AND folder = type::record('document_folder', $folder);",
        )
        .bind("document", document.id.clone())
        .bind("folder", input.folder.trim().to_string())
        .run()
        .await?;
    Ok(Filed {
        folders: folders_of(handle, &document.id).await?,
        id: document.id,
        folder: input.folder.trim().to_string(),
    })
}

// ─────────────────────────── required reading ───────────────────────────

/// Everybody who may sign in, for a picker: by address or name.
pub async fn people(handle: &Handle, page: &Page) -> Result<Listing<Person>> {
    let listing = xlarge_platform::identity::list_users_page(handle, page).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Person {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

/// The version in force handed to one person, or to everybody with a role now;
/// a person handed it already is not handed it twice (824).
pub async fn hand(ctx: &Ctx, input: Handing) -> Result<Handed> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    if found.state != "active" {
        return Err(AppError::new("documents.recalled").on_field("state"));
    }
    let person = tidy(input.person);
    let asked_role = tidy(input.role);
    let role = asked_role.clone().filter(|role| role != "nobody");
    let mut people: Vec<String> = Vec::new();
    if let Some(email) = &person {
        let user = xlarge_platform::identity::get_user(handle, email)
            .await
            .map_err(|_| {
                AppError::not_found("documents.no_such_person")
                    .with("email", email)
                    .on_field("person")
            })?;
        people.push(user.id);
    }
    if let Some(role) = &role {
        for user in xlarge_platform::identity::list_users(handle).await? {
            if (role == "everybody" || &user.role == role) && user.state == "active" {
                people.push(user.id);
            }
        }
    }
    if person.is_none() && role.is_none() {
        return Err(AppError::new("field.required").on_field("person"));
    }
    people.sort();
    people.dedup();
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(person) FROM document_reading
             WHERE document = type::record('document', $id) AND revision = $revision",
        )
        .bind(("id", found.id.clone()))
        .bind(("revision", found.revision))
        .await
        .map_err(AppError::from)?;
    let already: Vec<String> = response.take(0).map_err(AppError::from)?;
    let new: Vec<String> = people
        .into_iter()
        .filter(|person| !already.contains(person))
        .collect();
    if !new.is_empty() {
        handle
            .guarded(
                "FOR $person IN $people {
                     CREATE document_reading SET document = type::record('document', $id),
                         revision = $revision, person = type::record('app_user', $person),
                         handed_by = type::record('app_user', $by);
                 };",
            )
            .bind("id", found.id.clone())
            .bind("revision", found.revision)
            .bind("people", new.clone())
            .bind("by", ctx.principal().user.clone())
            .run()
            .await?;
    }
    let document = get(handle, &found.id).await?;
    Ok(Handed {
        id: found.id,
        person,
        role: asked_role,
        added: new.len() as i64,
        reading: document.reading,
    })
}

/// What this person still has to read, oldest first.
pub async fn my_reading(ctx: &Ctx) -> Result<Listing<Reading>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {READING_FIELDS} FROM document_reading
             WHERE person = type::record('app_user', $me) AND acknowledged_at = NONE
             ORDER BY handed_at"
        ))
        .bind(("me", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Reading> = response.take(0).map_err(AppError::from)?;
    names(ctx.handle(), &mut rows).await;
    // A row opens the document, where it is read and acknowledged.
    for row in &mut rows {
        row.id = row.document.clone();
    }
    Ok(Listing {
        rows,
        next_cursor: None,
    })
}

async fn reading(handle: &Handle, id: &str) -> Result<Reading> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {READING_FIELDS} FROM type::record('document_reading', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Reading> = response.take(0).map_err(AppError::from)?;
    let mut found =
        found.ok_or_else(|| AppError::not_found("documents.no_such_reading").on_field("id"))?;
    names(handle, std::slice::from_mut(&mut found)).await;
    Ok(found)
}

/// Read and acknowledged, by the person it was handed to and nobody else
/// (818), once (843): the version in force of the document named.
pub async fn acknowledge(ctx: &Ctx, document: &str) -> Result<Reading> {
    let handle = ctx.handle();
    let found = row(handle, document).await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM document_reading
             WHERE document = type::record('document', $id) AND revision = $revision
               AND person = type::record('app_user', $me)",
        )
        .bind(("id", found.id.clone()))
        .bind(("revision", found.revision))
        .bind(("me", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?;
    let mine: Vec<String> = response.take(0).map_err(AppError::from)?;
    let id = mine
        .into_iter()
        .next()
        .ok_or_else(|| AppError::forbidden("documents.not_yours_to_acknowledge").on_field("id"))?;
    if reading(handle, &id).await?.acknowledged {
        return Err(AppError::new("documents.acknowledged_once").on_field("id"));
    }
    handle
        .guarded(
            "UPDATE type::record('document_reading', $id) SET acknowledged_at = time::now(),
                 acknowledged_by = type::record('app_user', $by);",
        )
        .bind("id", id.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    reading(handle, &id).await
}

// ─────────────────────────── signature requests ───────────────────────────

pub async fn signature(handle: &Handle, id: &str) -> Result<Signature> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {SIGNATURE_FIELDS} FROM type::record('signature_request', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Signature> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("documents.no_such_signature").on_field("id"))
}

/// A request for somebody to sign a document that exists (838).
pub async fn request_signature(ctx: &Ctx, input: NewSignature) -> Result<Signature> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    let name = tidy(Some(input.signer_name))
        .ok_or_else(|| AppError::new("field.required").on_field("signerName"))?;
    let email = tidy(Some(input.signer_email))
        .map(|email| email.to_lowercase())
        .ok_or_else(|| AppError::new("field.required").on_field("signerEmail"))?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('signature_request', $id) SET
                 document = type::record('document', $document), signer_name = $name,
                 signer_email = $email, requested_by = type::record('app_user', $by);",
        )
        .bind("id", id.clone())
        .bind("document", found.id)
        .bind("name", name)
        .bind("email", email)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    signature(handle, &id).await
}

/// Signed or declined, only from pending and at the version read (848, 849).
pub async fn decide_signature(ctx: &Ctx, at: At, state: &str) -> Result<Signature> {
    let handle = ctx.handle();
    let found = signature(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("documents.stale").on_field("version"));
    }
    if !found.pending {
        return Err(AppError::new("documents.signature_decided").on_field("state"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('signature_request', $id) SET state = $state,
                 decided_at = time::now(), decided_by = type::record('app_user', $by),
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"documents.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("state", state.to_string())
        .bind("version", at.version)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    signature(handle, &found.id).await
}

// ─────────────────────────── the review alert ───────────────────────────

/// Thirty days before a document's review date the managers are told, once
/// per document and date: the rule's rows carry no `id`, so the same number
/// with a new date is new news (179).
pub async fn review_rule(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "documents.review_due".into(),
            name: "Document review due".into(),
            query: "SELECT number, review_on AS reviewOn FROM document \
                    WHERE state = 'active' AND review_on != NONE \
                    AND review_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 30d, '%Y-%m-%d')"
                .into(),
            code: "documents.alert.review_due".into(),
            level: Some(Level::Info),
            role: Some(Role::Manager),
            link: Some("screen:documents.documents".into()),
        },
    )
    .await
    .map(|_| ())
}
