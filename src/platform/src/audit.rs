//! What was done, by whom, in what order, and proof that the record is whole.
//!
//! Every write the registry runs leaves an entry here, except a write that says
//! it changed nothing, and a person's own preference (spec 153). Entries are numbered in
//! order and each one carries the hash of the one before it, so the trail is a
//! chain: change an entry and every later hash stops matching; remove one from
//! the middle and the numbers say so. The table itself refuses updates and
//! deletes, so tampering means reaching past the product to the database.
//!
//! What the chain cannot see is the newest entries removed from the end: what
//! is left is a whole chain, only shorter. ADR 0011 says why that waits for
//! signatures.
//!
//! The previous system wrote audit rows from twelve places, in three shapes,
//! with nothing linking them. An entry could be edited or dropped and nothing
//! anywhere would ever notice.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Principal;

/// The hash an empty chain starts from.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub seq: i64,
    pub at: DateTime<Utc>,
    pub actor: String,
    pub actor_email: String,
    pub kind: String,
    pub action: String,
    pub tenant: String,
    pub input: Option<serde_json::Value>,
    pub before: Option<serde_json::Value>,
    pub after: Option<serde_json::Value>,
    /// Which record this entry is about, when the action says (spec 008): the
    /// kind of record and its id, so that a record's history can be asked for.
    /// Entries written before the chain learned this carry neither.
    #[serde(default)]
    pub subject_kind: Option<String>,
    #[serde(default)]
    pub subject_id: Option<String>,
    /// The lending an agent spent on this entry (spec 033, ADR 0013): with
    /// `actor` and `kind`, the person, that an agent acted, and under what.
    /// Entries made otherwise carry none.
    #[serde(default)]
    pub lending: Option<String>,
    /// The connector an agent called through from outside (spec 036): with
    /// the lending, which program, under what. Entries made otherwise carry
    /// none.
    #[serde(default)]
    pub connector: Option<String>,
    /// The owner a delegation was held for (spec 149). The actor is the
    /// manager. Entries written otherwise, and every row from before the
    /// chain learned this, carry none. Hashed only when present.
    #[serde(default)]
    pub acting_for: Option<String>,
    /// Who asked for a write that waited for somebody's yes, when that was
    /// not whoever it ran as (`Ctx::asked_by`): account ids, the first to ask
    /// first. Hashed only when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<Vec<String>>,
    pub prev_hash: String,
    pub hash: String,
}

const FIELDS: &str = "seq, at, actor, actor_email, kind, action, tenant, \
                      input, before, after, subject_kind, subject_id, lending, connector, acting_for, asked_by, prev_hash, hash";

/// What one entry is about to say. The hash is computed from exactly this.
pub struct Record<'a> {
    pub tenant: &'a str,
    pub action: &'a str,
    pub principal: &'a Principal,
    pub input: Option<serde_json::Value>,
    pub before: Option<serde_json::Value>,
    pub after: Option<serde_json::Value>,
    /// The record this is about, when the action names one.
    pub subject: Option<Subject>,
}

/// The record an entry is about: its kind — the table it lives in — and its id.
/// Both, because an id alone is ambiguous across kinds (rule 120).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub kind: String,
    pub id: String,
}

/// Whom an entry names beside its actor.
#[derive(Clone, Copy, Default)]
struct Naming<'a> {
    /// The owner a delegation was held for, where the principal does not say.
    acting_for: Option<&'a str>,
    /// Who asked for the write (`Entry::asked_by`).
    asked_by: &'a [String],
}

impl Naming<'_> {
    fn asked_by(&self) -> Option<Vec<String>> {
        (!self.asked_by.is_empty()).then(|| self.asked_by.to_vec())
    }
}

/// Add an entry to the chain.
pub async fn write(handle: &Handle, record: Record<'_>) -> Result<Entry> {
    write_asked(handle, record, &[]).await
}

pub(crate) async fn write_asked(
    handle: &Handle,
    record: Record<'_>,
    asked_by: &[String],
) -> Result<Entry> {
    write_closing(
        handle,
        record,
        Naming {
            asked_by,
            ..Naming::default()
        },
        Closing::Nothing,
    )
    .await
}

/// The machine's lapse (spec 149). The actor carries no delegation, and the
/// entry still names the owner the delegation was held for.
pub(crate) async fn write_naming_the_owner(
    handle: &Handle,
    record: Record<'_>,
    owner: &str,
) -> Result<Entry> {
    let naming = Naming {
        acting_for: Some(owner),
        ..Naming::default()
    };
    write_closing(handle, record, naming, Closing::Nothing).await
}

async fn write_closing(
    handle: &Handle,
    record: Record<'_>,
    naming: Naming<'_>,
    closing: Closing<'_>,
) -> Result<Entry> {
    // Appends from this server take turns. Two appends at once read the same
    // head and collide on the next number, and under load that is not rare: it
    // was the ordinary outcome of two people saving at the same moment, and
    // the audit found that every loser's entry went missing while the chain
    // still called itself whole.
    let _turn = handle.turn().lock().await;

    // A write that was opened long ago and never closed is one whose server
    // stopped before the chain heard how it ended. It goes in first, so the
    // chain keeps the order things began in as nearly as it can.
    let cutoff = handle.now() - OPEN_FOR;
    if let Err(err) = close_opened_before(handle, cutoff).await {
        tracing::error!(
            error = %err,
            "writes left open by a stopped server could not be closed into the chain; they stay open"
        );
    }
    append_taking_turns(handle, &record, naming, closing).await
}

/// The append, again after a collision with another writer. The caller holds
/// this server's turn.
async fn append_taking_turns(
    handle: &Handle,
    record: &Record<'_>,
    naming: Naming<'_>,
    closing: Closing<'_>,
) -> Result<Entry> {
    // Another server, or the command line, can still collide with this one.
    // The loser reads the head again and links to the entry the winner wrote.
    let started = std::time::Instant::now();
    let mut attempt = 0;
    loop {
        attempt += 1;
        match append(handle, record, naming, closing).await {
            Err(err) if collided(&err) && crate::db::worth_another_try(attempt as u32, started) => {
                tracing::debug!(
                    attempt,
                    code = err.code,
                    "another writer took that number; trying again"
                );
                tokio::time::sleep(pause_before(attempt)).await;
            }
            // The transaction runner underneath keeps the same time and the
            // same pause: two places retrying one collision with different
            // fuses was a difference nobody chose.
            other => return other.map_err(crate::db::spent),
        }
    }
}

/// What an append closes besides writing its entry.
#[derive(Clone, Copy)]
enum Closing<'a> {
    Nothing,
    /// The open write this entry is the record of.
    Recorded(&'a str),
    /// An open write whose server stopped before saying how it ended.
    Unfinished(&'a str),
}

/// How long a write may stay open before the chain says it began and nobody
/// saw it end. Far longer than any write runs: a write still running past it
/// is recorded twice, once as unfinished and once as it ended, which says more
/// than the truth and never less.
pub const OPEN_FOR: chrono::TimeDelta = chrono::TimeDelta::hours(1);

/// A write the door has let in and the chain has not yet recorded (ADR 0011).
///
/// The change and its entry cannot be one transaction: a handler is a
/// module's own code, and it writes in transactions of its own. So the door
/// writes this first, before the handler runs, and the entry and the end of
/// this row are one transaction. Whatever stops the call between the change
/// and its entry — a dropped request, a failed append, a server that dies —
/// leaves this row behind, and the chain takes it in as a write that began and
/// was not seen to end: when the call is dropped, at once; after a crash, with
/// the next entry written once [`OPEN_FOR`] has passed.
///
/// The row says who and which action, and which fields were sent, never what
/// they held: a handler can say a field is personal while it runs, and the
/// row is written before it does.
pub struct Opened {
    handle: Handle,
    id: String,
    state: std::sync::atomic::AtomicU8,
}

/// Nothing has been said yet: the call is still running, or was dropped.
const STILL_OPEN: u8 = 0;
/// The entry was written, and closed the row with it.
const RECORDED: u8 = 1;
/// The entry could not be written; the row stays for the chain to take in.
const KEPT: u8 = 2;
/// Nothing more to do: recorded, closed as unfinished, or not a change.
const SETTLED: u8 = 3;

impl Opened {
    /// The call ended. A write that owed no entry — refused, or one that said
    /// it changed nothing — leaves no row behind. One whose entry could not be
    /// written is closed into the chain as unfinished now, or by a later
    /// append when the chain still says no.
    pub async fn ended(&self) {
        use std::sync::atomic::Ordering;
        match self.state.swap(SETTLED, Ordering::SeqCst) {
            STILL_OPEN => {
                let gone = match self
                    .handle
                    .conn()
                    .query("DELETE type::record('audit_open', $id)")
                    .bind(("id", self.id.clone()))
                    .await
                {
                    Ok(response) => response.check().map(|_| ()),
                    Err(err) => Err(err),
                };
                if let Err(err) = gone {
                    // Left open, it reaches the chain as unfinished: a write
                    // that owed nothing is said once more than needed.
                    tracing::warn!(error = %err, "an open write that owed no entry could not be closed");
                }
            }
            KEPT => {
                if let Err(err) = close_unfinished(&self.handle, &self.id).await {
                    tracing::error!(
                        error = %err,
                        open = self.id,
                        "a write whose entry failed is still open; the chain takes it in later"
                    );
                }
            }
            _ => {}
        }
    }
}

impl Drop for Opened {
    /// The call was dropped before it ended: the request was cancelled, or the
    /// task it ran on was. Whatever the handler committed has happened, so the
    /// chain takes the write in as unfinished.
    fn drop(&mut self) {
        let state = *self.state.get_mut();
        if state != STILL_OPEN && state != KEPT {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let handle = self.handle.clone();
        let id = std::mem::take(&mut self.id);
        runtime.spawn(async move {
            if let Err(err) = close_unfinished(&handle, &id).await {
                tracing::error!(
                    error = %err,
                    open = id,
                    "a dropped write is still open; the chain takes it in later"
                );
            }
        });
    }
}

/// Say that a write is about to happen, before its handler runs. The door
/// refuses the write when this cannot be written: a change the chain could
/// not hear of is a change that does not happen.
pub async fn open(handle: &Handle, record: Record<'_>) -> Result<Opened> {
    open_asked(handle, record, &[]).await
}

/// [`open`], for a write these people asked for.
pub(crate) async fn open_asked(
    handle: &Handle,
    record: Record<'_>,
    asked_by: &[String],
) -> Result<Opened> {
    let naming = Naming {
        asked_by,
        ..Naming::default()
    };
    let id = crate::ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('audit_open', $id) SET
                 at = $at, actor = $actor, kind = $kind, action = $action,
                 tenant = $tenant, input = $input,
                 subject_kind = $subject_kind, subject_id = $subject_id,
                 lending = $lending, connector = $connector, acting_for = $acting_for,
                 asked_by = $asked_by",
        )
        .bind(("id", id.clone()))
        .bind(("asked_by", naming.asked_by()))
        .bind(("at", handle.now()))
        .bind(("actor", record.principal.user.clone()))
        .bind(("kind", record.principal.kind.clone()))
        .bind(("action", record.action.to_string()))
        .bind(("tenant", record.tenant.to_string()))
        .bind(("input", record.input.map(as_stored)))
        .bind((
            "subject_kind",
            record.subject.as_ref().map(|subject| subject.kind.clone()),
        ))
        .bind((
            "subject_id",
            record.subject.as_ref().map(|subject| subject.id.clone()),
        ))
        .bind((
            "lending",
            record
                .principal
                .lendings
                .first()
                .map(|lent| lent.id.clone()),
        ))
        .bind(("connector", record.principal.connector.clone()))
        .bind((
            "acting_for",
            record
                .principal
                .delegation
                .as_ref()
                .map(|held| held.owner.clone()),
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(Opened {
        handle: handle.clone(),
        id,
        state: std::sync::atomic::AtomicU8::new(STILL_OPEN),
    })
}

/// Add the entry an open write is waiting for, and close it in the same
/// transaction. When the entry cannot be written the write stays open, and
/// the chain takes it in as unfinished.
pub async fn write_opened(opened: &Opened, record: Record<'_>) -> Result<Entry> {
    write_opened_asked(opened, record, &[]).await
}

/// [`write_opened`], for a write these people asked for.
pub(crate) async fn write_opened_asked(
    opened: &Opened,
    record: Record<'_>,
    asked_by: &[String],
) -> Result<Entry> {
    use std::sync::atomic::Ordering;
    let naming = Naming {
        asked_by,
        ..Naming::default()
    };
    let closing = Closing::Recorded(&opened.id);
    let written = write_closing(&opened.handle, record, naming, closing).await;
    let state = if written.is_ok() { RECORDED } else { KEPT };
    let _ = opened
        .state
        .compare_exchange(STILL_OPEN, state, Ordering::SeqCst, Ordering::SeqCst);
    written
}

/// One open write, as the door wrote it.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct OpenRow {
    id: String,
    at: DateTime<Utc>,
    actor: String,
    kind: String,
    action: String,
    tenant: String,
    input: Option<serde_json::Value>,
    subject_kind: Option<String>,
    subject_id: Option<String>,
    lending: Option<String>,
    connector: Option<String>,
    acting_for: Option<String>,
    asked_by: Option<Vec<String>>,
}

const OPEN_FIELDS: &str = "record::id(id) AS id, at, actor, kind, action, tenant, input, \
                           subject_kind, subject_id, lending, connector, acting_for, asked_by";

/// Close one open write into the chain as unfinished, taking this server's
/// turn. Nothing when it was closed already.
async fn close_unfinished(handle: &Handle, id: &str) -> Result<()> {
    let _turn = handle.turn().lock().await;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {OPEN_FIELDS} FROM type::record('audit_open', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<OpenRow> = response.take(0).map_err(AppError::from)?;
    for row in rows {
        close_row(handle, row).await?;
    }
    Ok(())
}

/// Close every write opened before `cutoff` into the chain as unfinished. The
/// caller holds this server's turn.
async fn close_opened_before(handle: &Handle, cutoff: DateTime<Utc>) -> Result<()> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {OPEN_FIELDS} FROM audit_open WHERE at < $cutoff ORDER BY at ASC"
        ))
        .bind(("cutoff", cutoff))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<OpenRow> = response.take(0).map_err(AppError::from)?;
    for row in rows {
        close_row(handle, row).await?;
    }
    Ok(())
}

/// The entry of a write that began and was not seen to end: who, which
/// action, about which record, which fields were sent, and when it began.
async fn close_row(handle: &Handle, row: OpenRow) -> Result<()> {
    let principal = Principal {
        user: row.actor,
        kind: row.kind,
        lendings: row
            .lending
            .map(|id| {
                vec![crate::lending::Lent {
                    id,
                    rights: String::new(),
                }]
            })
            .unwrap_or_default(),
        connector: row.connector,
        ..Principal::system()
    };
    let record = Record {
        tenant: &row.tenant,
        action: &row.action,
        principal: &principal,
        input: row.input,
        before: None,
        after: Some(serde_json::json!({
            "unfinished": true,
            "began": row.at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
        })),
        subject: row
            .subject_kind
            .zip(row.subject_id)
            .map(|(kind, id)| Subject { kind, id }),
    };
    match append_taking_turns(
        handle,
        &record,
        Naming {
            acting_for: row.acting_for.as_deref(),
            asked_by: row.asked_by.as_deref().unwrap_or_default(),
        },
        Closing::Unfinished(&row.id),
    )
    .await
    {
        Ok(_) => {
            tracing::warn!(
                action = record.action,
                open = row.id,
                "a write began and was not seen to end; the chain says so"
            );
            Ok(())
        }
        Err(err) if err.code == "audit.already_closed" => Ok(()),
        Err(err) => Err(err),
    }
}

/// Whether an append failed because another writer got there first.
fn collided(err: &AppError) -> bool {
    err.code == "db.duplicate" || err.code == "db.conflict"
}

/// A little longer each time, and not the same for everybody, so that writers
/// who collided once do not collide again on the same beat. `db`'s, because the
/// transaction runner retries on the same collision and there is one right
/// answer to how long to wait.
fn pause_before(attempt: u64) -> std::time::Duration {
    crate::db::pause_before(attempt as u32)
}

async fn append(
    handle: &Handle,
    record: &Record<'_>,
    naming: Naming<'_>,
    closing: Closing<'_>,
) -> Result<Entry> {
    let previous = head(handle).await?;
    let seq = previous.as_ref().map_or(0, |entry| entry.seq) + 1;
    let prev_hash = previous
        .as_ref()
        .map_or_else(|| GENESIS.to_string(), |entry| entry.hash.clone());

    let at = Utc::now();
    let input = record.input.clone().map(as_stored);
    let before = record.before.clone().map(as_stored);
    let after = record.after.clone().map(as_stored);
    let hash = digest_of(&Hashed {
        seq,
        at,
        actor: &record.principal.user,
        // Whoever acted is named by their account alone (spec 029): an
        // address written here could never be taken back when the account
        // is deleted, and the account says the address whenever it is asked.
        // Rows written before keep theirs; the chain is never rewritten.
        actor_email: "",
        kind: &record.principal.kind,
        action: record.action,
        tenant: record.tenant,
        input: input.as_ref(),
        before: before.as_ref(),
        after: after.as_ref(),
        subject: record
            .subject
            .as_ref()
            .map(|subject| (subject.kind.as_str(), subject.id.as_str())),
        // The lending this call spent: the registry narrows an agent's
        // context to the one that let the call through (spec 211).
        lending: record
            .principal
            .lendings
            .first()
            .map(|lent| lent.id.as_str()),
        connector: record.principal.connector.as_deref(),
        acting_for: naming.acting_for.or_else(|| {
            record
                .principal
                .delegation
                .as_ref()
                .map(|held| held.owner.as_str())
        }),
        asked_by: naming.asked_by,
        prev_hash: &prev_hash,
    });

    let create = format!(
        "CREATE type::record('audit', $id) SET
             seq = $seq, at = $at, actor = $actor, actor_email = $email,
             kind = $kind, action = $action, tenant = $tenant,
             input = $input, before = $before, after = $after,
             subject_kind = $subject_kind, subject_id = $subject_id,
             lending = $lending, connector = $connector, acting_for = $acting_for,
             asked_by = $asked_by, prev_hash = $prev, hash = $hash
         RETURN {FIELDS}"
    );
    // The entry and the end of the open write it closes are one transaction:
    // either the chain has the entry and the write is no longer open, or the
    // write is still open and the chain is as it was.
    let (statement, created) = match closing {
        Closing::Nothing => (create, 0),
        Closing::Recorded(_) => (
            format!("BEGIN;\n{create};\nDELETE type::record('audit_open', $open);\nCOMMIT;"),
            1,
        ),
        // Two closers of one stopped write (this server's, after a dropped
        // call, and the sweep of another) must not both write it.
        Closing::Unfinished(_) => (
            format!(
                "BEGIN;
                 IF !record::exists(type::record('audit_open', $open)) {{
                     THROW '{{\"code\":\"audit.already_closed\"}}'
                 }};
                 {create};
                 DELETE type::record('audit_open', $open);
                 COMMIT;"
            ),
            2,
        ),
    };
    let open = match closing {
        Closing::Nothing => None,
        Closing::Recorded(id) | Closing::Unfinished(id) => Some(id.to_string()),
    };
    let mut response = handle
        .conn()
        .query(statement)
        .bind(("open", open))
        .bind(("id", crate::ids::new_id()))
        .bind(("seq", seq))
        .bind(("at", at))
        .bind(("actor", record.principal.user.clone()))
        .bind(("email", String::new()))
        .bind(("kind", record.principal.kind.clone()))
        .bind(("action", record.action.to_string()))
        .bind(("tenant", record.tenant.to_string()))
        .bind(("input", input))
        .bind(("before", before))
        .bind(("after", after))
        .bind((
            "subject_kind",
            record.subject.as_ref().map(|subject| subject.kind.clone()),
        ))
        .bind((
            "subject_id",
            record.subject.as_ref().map(|subject| subject.id.clone()),
        ))
        .bind((
            "lending",
            record
                .principal
                .lendings
                .first()
                .map(|lent| lent.id.clone()),
        ))
        .bind(("connector", record.principal.connector.clone()))
        .bind((
            "acting_for",
            naming.acting_for.map(str::to_string).or_else(|| {
                record
                    .principal
                    .delegation
                    .as_ref()
                    .map(|held| held.owner.clone())
            }),
        ))
        .bind(("asked_by", naming.asked_by()))
        .bind(("prev", prev_hash))
        .bind(("hash", hash))
        .await
        .map_err(AppError::from)?;
    // Not the lowest-numbered error: in a failed transaction every statement
    // but the one that failed says only that it was not executed.
    let errors = response.take_errors();
    if !errors.is_empty() {
        return Err(crate::db::first_real_error(errors));
    }
    let entry: Option<Entry> = response.take(created).map_err(AppError::from)?;
    entry.ok_or_else(|| AppError::internal("audit.not_written"))
}

/// The newest entry, or nothing at all when the chain has not started.
pub async fn head(handle: &Handle) -> Result<Option<Entry>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM audit ORDER BY seq DESC LIMIT 1"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Every entry, oldest first.
pub async fn all(handle: &Handle) -> Result<Vec<Entry>> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM audit ORDER BY seq ASC"))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What one entry says about its subject after the action.
#[derive(Debug, Deserialize, SurrealValue)]
pub struct SubjectChange {
    pub subject_id: String,
    pub after: Option<serde_json::Value>,
}

const NEXT_ID: &str = "LET $i = $i + 1;";
const BY_SUBJECT: &str = "SELECT subject_id, after FROM audit WITH INDEX audit_subject
    WHERE subject_kind = $kind AND subject_id = $ids[$i] AND action = $action";

/// Every entry for this action and these subjects in the handle's chain.
/// Entries may still name the workspace as it was before a restore.
pub async fn changes_for(
    handle: &Handle,
    action: &str,
    kind: &str,
    ids: &[&str],
) -> Result<Vec<SubjectChange>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // IN uses only the kind half of audit_subject. Send one equality per
    // id in a single request so the planner can use both halves each time.
    let each = format!("{NEXT_ID} {BY_SUBJECT};\n").repeat(ids.len());
    let mut response = handle
        .conn()
        .query(each)
        .bind(("i", -1))
        .bind(("ids", ids.to_vec()))
        .bind(("kind", kind.to_owned()))
        .bind(("action", action.to_owned()))
        .await?
        .check()?;
    let mut changes = Vec::new();
    for i in 0..ids.len() {
        // Each LET has its own result before the SELECT.
        let rows: Vec<SubjectChange> = response.take(2 * i + 1)?;
        changes.extend(rows);
    }
    Ok(changes)
}

/// What a person asks the chain (spec 008). Every part is optional, and the
/// parts given are all met.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    /// The acting person's e-mail, whatever its case.
    #[serde(default)]
    pub actor: Option<String>,
    /// The action exactly, or everything it starts with when it ends in `*`
    /// (rule 121): `lab_samples.*`.
    #[serde(default)]
    pub action: Option<String>,
    /// From the start of this day, in the workspace's timezone, or from this
    /// instant.
    #[serde(default)]
    pub from: Option<String>,
    /// Up to the end of this day, or up to this instant; the bound itself is
    /// never included (rule 119).
    #[serde(default)]
    pub until: Option<String>,
    /// One record's history: its kind and id together (rule 120).
    #[serde(default)]
    pub subject_kind: Option<String>,
    #[serde(default)]
    pub subject_id: Option<String>,
}

/// One entry as a person reads it: when, who, what, about which record, and
/// which fields it changed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub id: String,
    pub seq: i64,
    pub at: DateTime<Utc>,
    /// Who acted: their account's address now, [`DELETED_ACCOUNT`] for a
    /// deleted one, or the machine's name. Since spec 029 the row holds the
    /// account alone, which is what the hash covers.
    pub actor: String,
    /// Whether a person or an agent holding their token did it.
    pub kind: String,
    pub action: String,
    pub subject_kind: Option<String>,
    pub subject_id: Option<String>,
    /// The fields the entry changed, sorted (rule 112). None for a write that
    /// kept no before-image: a record made rather than changed.
    pub changed: Vec<String>,
    /// Who asked for it, said as `actor` is, when it ran as somebody else.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub asked_by: Vec<String>,
}

/// What a row's actor shows when it names a deleted account: a word of the
/// dictionary, never the address the account had.
pub const DELETED_ACCOUNT: &str = "audit.deleted_account";

/// The address each account that acted has now, or [`DELETED_ACCOUNT`] for one
/// deleted (spec 029). Read when the chain is read, so an address changed or
/// taken away is never shown as it was.
async fn who_acted<'a>(
    handle: &Handle,
    actors: impl Iterator<Item = &'a str>,
) -> Result<std::collections::HashMap<String, String>> {
    let ids: std::collections::BTreeSet<String> = actors.map(str::to_string).collect();
    if ids.is_empty() {
        return Ok(Default::default());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, email, state FROM app_user
             WHERE record::id(id) IN $ids",
        )
        .bind(("ids", ids.into_iter().collect::<Vec<_>>()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let id = row["id"].as_str()?.to_string();
            let shown = if row["state"] == "deleted" {
                DELETED_ACCOUNT.to_string()
            } else {
                row["email"].as_str()?.to_string()
            };
            Some((id, shown))
        })
        .collect())
}

/// The machine, a portal's customer or an account no longer there: the
/// address the row was written with, when it has one, else the actor's name
/// (`system`).
fn shown_without_an_account(actor: &str, written: &str) -> String {
    if written.is_empty() {
        actor.to_string()
    } else {
        written.to_string()
    }
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct Read {
    id: String,
    seq: i64,
    at: DateTime<Utc>,
    actor: String,
    actor_email: String,
    kind: String,
    action: String,
    #[serde(default)]
    subject_kind: Option<String>,
    #[serde(default)]
    subject_id: Option<String>,
    #[serde(default)]
    before: Option<serde_json::Value>,
    #[serde(default)]
    after: Option<serde_json::Value>,
    #[serde(default)]
    asked_by: Option<Vec<String>>,
}

const READ_FIELDS: &str = "record::id(id) AS id, seq, at, actor, actor_email, kind, action, \
                           subject_kind, subject_id, before, after, asked_by";

/// The chain read back for a person, newest first (rule 114), a page at a time
/// (spec 008). `timezone` is the workspace's, which is where a day asked for by
/// its date begins and ends.
pub async fn read_back(
    handle: &Handle,
    asked: &Asked,
    timezone: &str,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Line>> {
    use crate::page::{Cursor, SortKey, Source};

    // The conditions are the product's own words, chosen by which parts were
    // asked; what was typed travels only as a bound value.
    let mut filter: Vec<&'static str> = Vec::new();
    let mut binds: Vec<(&'static str, serde_json::Value)> = Vec::new();
    if let Some(actor) = asked
        .actor
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        // Asked by address: the account it is now, and the rows written
        // before spec 029 that still carry it.
        let account = crate::identity::get_user(handle, actor)
            .await
            .ok()
            .map(|user| user.id);
        filter.push(
            "(actor = $account OR string::lowercase(actor_email) = string::lowercase($actor))",
        );
        binds.push(("account", account.unwrap_or_default().into()));
        binds.push(("actor", actor.into()));
    }
    if let Some(action) = asked
        .action
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        match action.strip_suffix('*') {
            Some(prefix) => {
                filter.push("string::starts_with(action, $action)");
                binds.push(("action", prefix.into()));
            }
            None => {
                filter.push("action = $action");
                binds.push(("action", action.into()));
            }
        }
    }
    if let Some(from) = asked
        .from
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        // Cast: a datetime compared with a string is compared by type, not by
        // value, and every entry was "after" any moment written as text.
        filter.push("at >= type::datetime($from)");
        binds.push(("from", instant(from, timezone, false)?.into()));
    }
    if let Some(until) = asked
        .until
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        filter.push("at < type::datetime($until)");
        binds.push(("until", instant(until, timezone, true)?.into()));
    }
    match (asked.subject_kind.as_deref(), asked.subject_id.as_deref()) {
        (Some(kind), Some(id)) => {
            filter.push("subject_kind = $kind AND subject_id = $id");
            binds.push(("kind", kind.into()));
            binds.push(("id", id.into()));
        }
        (None, None) => {}
        _ => {
            return Err(AppError::new("audit.subject_needs_both").on_field("subjectKind"));
        }
    }

    let read: crate::page::Listing<Read> = crate::page::read(
        handle,
        Source {
            table: "audit",
            fields: READ_FIELDS,
            order_by: "seq",
            sort_key: SortKey::Number,
            newest_first: true,
            filter: &filter,
        },
        page,
        binds,
        |row: &Read| Cursor::at(row.seq.to_string(), row.id.clone()),
    )
    .await?;
    let mut people: Vec<&str> = Vec::new();
    for row in &read.rows {
        people.push(&row.actor);
        people.extend(row.asked_by.iter().flatten().map(String::as_str));
    }
    let named = who_acted(handle, people.into_iter()).await?;
    Ok(crate::page::Listing {
        rows: read
            .rows
            .into_iter()
            .map(|row| Line {
                // A record made has no fields that changed: what it was made
                // with is the record itself, on its own screen, and a list of
                // every field it has said nothing the entry's action did not.
                changed: match &row.before {
                    Some(before) => changed(Some(before), row.after.as_ref()),
                    None => vec![],
                },
                id: row.id,
                seq: row.seq,
                at: row.at,
                actor: named
                    .get(&row.actor)
                    .cloned()
                    .unwrap_or_else(|| shown_without_an_account(&row.actor, &row.actor_email)),
                kind: row.kind,
                action: row.action,
                subject_kind: row.subject_kind,
                subject_id: row.subject_id,
                asked_by: row
                    .asked_by
                    .unwrap_or_default()
                    .into_iter()
                    .map(|asker| named.get(&asker).cloned().unwrap_or(asker))
                    .collect(),
            })
            .collect(),
        next_cursor: read.next_cursor,
    })
}

/// A bound of the window: a day in the workspace's timezone, whose start opens
/// the window and whose end closes it, or an instant as it is written.
fn instant(given: &str, timezone: &str, closing: bool) -> Result<String> {
    if let Ok(date) = chrono::NaiveDate::parse_from_str(given, "%Y-%m-%d") {
        let day = crate::clock::LocalDay {
            date,
            timezone: timezone.to_string(),
        };
        let at = if closing {
            day.ends_at()
        } else {
            day.starts_at()
        };
        return Ok(at.to_rfc3339());
    }
    DateTime::parse_from_rfc3339(given)
        .map(|at| at.with_timezone(&Utc).to_rfc3339())
        .map_err(|_| {
            AppError::new("audit.not_a_moment")
                .with("value", given)
                .on_field(if closing { "until" } else { "from" })
        })
}

/// Which fields an entry changed, in alphabetical order (rule 112): a key only
/// before, only after, or with a different value; what stayed the same is left
/// out. A write with no before-image changed every field it answered with.
///
/// A personal field is in the chain only as a marker (`registry::mark`): the
/// before-image says `[personal]` and the write says whether the value moved.
/// Compared as text the two always differ, so every personal field of every
/// write read as changed; the write's own word, `[personal: unchanged]`, is
/// what says it did not (spec 030).
pub fn changed(
    before: Option<&serde_json::Value>,
    after: Option<&serde_json::Value>,
) -> Vec<String> {
    let empty = serde_json::Map::new();
    let old = before
        .and_then(serde_json::Value::as_object)
        .unwrap_or(&empty);
    let new = after
        .and_then(serde_json::Value::as_object)
        .unwrap_or(&empty);
    let mut keys: Vec<String> = old
        .keys()
        .chain(new.keys())
        .filter(|key| {
            let now = new.get(*key);
            if now.and_then(serde_json::Value::as_str) == Some(crate::registry::PERSONAL_UNCHANGED)
            {
                return false;
            }
            old.get(*key) != now
        })
        .cloned()
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// What a walk of the chain found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// Every entry hashes to what it says, and each points at the one before.
    Whole { entries: usize },
    /// One entry no longer hashes to its own contents.
    Changed { seq: i64 },
    /// An entry does not point at the one before it, or a number is missing.
    Broken { seq: i64, expected: String },
}

impl Verdict {
    pub fn is_whole(&self) -> bool {
        matches!(self, Verdict::Whole { .. })
    }
}

/// Walk the chain and say whether it is whole.
///
/// This is the question an auditor asks, and the answer has to be computable by
/// anybody with a copy of the database: nothing here depends on a secret.
pub async fn verify(handle: &Handle) -> Result<Verdict> {
    let entries = all(handle).await?;
    let mut previous_hash = GENESIS.to_string();
    let mut previous_seq = 0;

    for entry in &entries {
        if entry.seq != previous_seq + 1 {
            return Ok(Verdict::Broken {
                seq: entry.seq,
                expected: format!("{}", previous_seq + 1),
            });
        }
        if entry.prev_hash != previous_hash {
            return Ok(Verdict::Broken {
                seq: entry.seq,
                expected: previous_hash,
            });
        }
        let recomputed = digest_of(&Hashed {
            seq: entry.seq,
            at: entry.at,
            actor: &entry.actor,
            actor_email: &entry.actor_email,
            kind: &entry.kind,
            action: &entry.action,
            tenant: &entry.tenant,
            input: entry.input.as_ref(),
            before: entry.before.as_ref(),
            after: entry.after.as_ref(),
            subject: entry
                .subject_kind
                .as_deref()
                .zip(entry.subject_id.as_deref()),
            lending: entry.lending.as_deref(),
            connector: entry.connector.as_deref(),
            acting_for: entry.acting_for.as_deref(),
            asked_by: entry.asked_by.as_deref().unwrap_or_default(),
            prev_hash: &entry.prev_hash,
        });
        if recomputed != entry.hash {
            return Ok(Verdict::Changed { seq: entry.seq });
        }
        previous_hash = entry.hash.clone();
        previous_seq = entry.seq;
    }

    Ok(Verdict::Whole {
        entries: entries.len(),
    })
}

/// Everything an entry says, which is everything its hash covers. Who did it
/// is part of what happened: the e-mail shown beside an entry and whether an
/// agent was holding the token are both in here, because the phase-end audit
/// found they were not, and a copy of the database could name somebody else
/// and still check out as whole.
struct Hashed<'a> {
    seq: i64,
    at: DateTime<Utc>,
    actor: &'a str,
    actor_email: &'a str,
    kind: &'a str,
    action: &'a str,
    tenant: &'a str,
    input: Option<&'a serde_json::Value>,
    before: Option<&'a serde_json::Value>,
    after: Option<&'a serde_json::Value>,
    /// The record it is about, when there is one: `(kind, id)`.
    subject: Option<(&'a str, &'a str)>,
    /// The lending an agent spent, when one did.
    lending: Option<&'a str>,
    /// The connector it called through, when it came from outside.
    connector: Option<&'a str>,
    /// The owner a delegation was held for, when the actor was the manager.
    acting_for: Option<&'a str>,
    /// Who asked for it, when that was somebody else.
    asked_by: &'a [String],
    prev_hash: &'a str,
}

/// The hash of one entry: its contents and the hash before it, in a fixed
/// order. Written by hand rather than from a serialiser, because the day a
/// serialiser changes how it orders keys is the day every old hash would stop
/// matching and nobody would know why.
fn digest_of(entry: &Hashed<'_>) -> String {
    let mut hasher = Sha256::new();
    for part in [
        entry.seq.to_string(),
        entry.at.to_rfc3339(),
        entry.actor.to_string(),
        entry.actor_email.to_string(),
        entry.kind.to_string(),
        entry.action.to_string(),
        entry.tenant.to_string(),
        canonical(entry.input),
        canonical(entry.before),
        canonical(entry.after),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\n");
    }
    // What the entry is about, only when it says: an entry written before the
    // chain learned to name its record hashes exactly as it always did, and one
    // that names a record cannot be moved to another without the chain saying
    // so (spec 008).
    if let Some((kind, id)) = entry.subject {
        for part in [kind, id] {
            hasher.update(part.as_bytes());
            hasher.update(b"\n");
        }
    }
    // The lending an agent spent, only when there is one (spec 033): every
    // entry made before, and every one a person makes, hashes as it did, and
    // an entry made under a lending cannot be passed off as the person's own.
    if let Some(lending) = entry.lending {
        hasher.update(b"lending ");
        hasher.update(lending.as_bytes());
        hasher.update(b"\n");
    }
    // The connector, the same way (spec 036): only when there is one, so
    // every entry made before hashes as it did.
    if let Some(connector) = entry.connector {
        hasher.update(b"connector ");
        hasher.update(connector.as_bytes());
        hasher.update(b"\n");
    }
    // Who a delegation was held for, only when the actor carried one (spec
    // 149): every entry made before, and every one an owner makes, hashes as
    // it did. An entry made under a delegation cannot be passed off as the
    // owner's own act.
    if let Some(acting_for) = entry.acting_for {
        hasher.update(b"acting_for ");
        hasher.update(acting_for.as_bytes());
        hasher.update(b"\n");
    }
    // Who asked for a write that ran as somebody else, one by one and in
    // order; none of them for every other entry, which hashes as it did.
    for asker in entry.asked_by {
        hasher.update(b"asked_by ");
        hasher.update(asker.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(entry.prev_hash.as_bytes());
    hex::encode(hasher.finalize())
}

/// A value as the database will hand it back. The hash is checked against what
/// is read, so it has to be computed from that rather than from what arrived:
/// an integer too large for the database comes back as a float, and an entry
/// hashed from the integer would read as tampered with on a chain nobody
/// touched.
fn as_stored(value: serde_json::Value) -> serde_json::Value {
    let original = value.clone();
    serde_json::Value::from_value(value.into_value()).unwrap_or(original)
}

/// One JSON value, always written the same way: keys sorted, no spaces. Two
/// machines must agree on the bytes or the chain is not checkable anywhere but
/// where it was written.
pub(crate) fn canonical(value: Option<&serde_json::Value>) -> String {
    match value {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(value) => write_canonical(value),
    }
}

fn write_canonical(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let inner: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{}:{}", quoted(key), write_canonical(&map[key])))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        serde_json::Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(write_canonical).collect();
            format!("[{}]", inner.join(","))
        }
        serde_json::Value::String(text) => quoted(text),
        other => other.to_string(),
    }
}

fn quoted(text: &str) -> String {
    serde_json::Value::String(text.to_string()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn both_audit_lookups_use_the_subject_index() -> Result<()> {
        use crate::db::{Db, TenantId};
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        crate::identity::migrate(&handle).await?;
        for (kind, action, ids) in [
            ("signing_key", "esign.generate_key", vec!["one"]),
            ("signature", "esign.sign", vec!["one", "two"]),
        ] {
            let query = format!("{NEXT_ID} EXPLAIN {BY_SUBJECT};");
            let mut response = handle
                .conn()
                .query(query.repeat(ids.len()))
                .bind(("i", -1))
                .bind(("ids", ids.clone()))
                .bind(("kind", kind))
                .bind(("action", action))
                .await?
                .check()?;
            for (i, id) in ids.iter().enumerate() {
                let plan: Option<String> = response.take(2 * i + 1)?;
                let plan = plan.expect("a plan");
                let access = format!("index: audit_subject, access: ['{kind}', '{id}']");
                assert!(
                    plan.contains("IndexScan")
                        && plan.contains(&access)
                        && !plan.contains("TableScan"),
                    "{plan}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn the_same_content_hashes_the_same_way_whatever_order_it_arrived_in() {
        let one: serde_json::Value = serde_json::from_str(r#"{"b":2,"a":1}"#).expect("json");
        let two: serde_json::Value = serde_json::from_str(r#"{"a":1,"b":2}"#).expect("json");
        assert_eq!(canonical(Some(&one)), canonical(Some(&two)));
        assert_eq!(canonical(Some(&one)), r#"{"a":1,"b":2}"#);
    }

    #[test]
    fn nothing_and_null_are_the_same_absence() {
        assert_eq!(canonical(None), "");
        assert_eq!(canonical(Some(&serde_json::Value::Null)), "");
    }

    #[test]
    fn a_nested_value_is_written_the_same_way_all_the_way_down() {
        let value = serde_json::json!({ "z": [{"b": 1, "a": 2}], "a": "x" });
        assert_eq!(canonical(Some(&value)), r#"{"a":"x","z":[{"a":2,"b":1}]}"#);
    }
}
