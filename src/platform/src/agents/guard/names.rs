use std::collections::HashSet;

use super::{SHORTEST_NAME, normalized};
use crate::db::Handle;
use crate::error::{AppError, Result};

/// The words a model request uses for its own protocol: JSON keys, message
/// roles and the names inside a tool definition. A record named one of these
/// cannot be told apart from the request itself, so it is left out of the
/// name index: one customer called `role` must not refuse every call in the
/// workspace. The spellings are already folded like a display name (case,
/// punctuation and underscores are gone, so `tool_calls` is `toolcalls`).
const PROTOCOL_WORDS: &[&str] = &[
    // Chat Completions request fields.
    "model",
    "messages",
    "role",
    "content",
    "name",
    "toolcalls",
    "toolcallid",
    "function",
    "arguments",
    "tools",
    "toolchoice",
    "paralleltoolcalls",
    "responseformat",
    "jsonschema",
    "schema",
    "stream",
    "streamoptions",
    "stop",
    "maxtokens",
    "maxcompletiontokens",
    "temperature",
    "topp",
    "topk",
    "presencepenalty",
    "frequencypenalty",
    "logitbias",
    "logprobs",
    "toplogprobs",
    "user",
    "seed",
    "servicetier",
    "store",
    "metadata",
    "modalities",
    "audio",
    "voice",
    "prediction",
    "reasoningeffort",
    "websearchoptions",
    "searchcontextsize",
    // Message roles and content parts.
    "system",
    "developer",
    "assistant",
    "tool",
    "type",
    "id",
    "text",
    "imageurl",
    "inputaudio",
    "file",
    "fileid",
    "refusal",
    "detail",
    "format",
    // Tool definitions, JSON Schema and the fields Anthropic adds.
    "description",
    "parameters",
    "properties",
    "required",
    "enum",
    "items",
    "additionalproperties",
    "strict",
    "inputschema",
    "cachecontrol",
    "tooluse",
    "toolresult",
    "tooluseid",
    "iserror",
    "image",
    "source",
    "mediatype",
    "data",
    "beta",
    "thinking",
    "budgettokens",
    "stopsequences",
    "input",
];

/// Whether a folded display name is a word the request itself uses.
fn protocol_word(folded: &str) -> bool {
    PROTOCOL_WORDS.contains(&folded)
}

/// One record the workspace has a display name for: what the person reads, the
/// table it lives in, and its id. The guard keeps every one of them folded;
/// part C of spec 148 builds its references from the same index, so a word is
/// found and replaced by the same Turkish-aware match in both places.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DisplayName {
    /// The name as the record spells it.
    pub display: String,
    /// Its folded form, as [`normalized`] makes it.
    pub folded: String,
    /// The table the record lives in (`partner`, `product`, …).
    pub kind: String,
    /// The record's id, with its table (`partner:abc123`).
    pub id: String,
}

impl DisplayName {
    /// One name, folded the one way this product matches Turkish.
    pub fn new(display: &str, kind: &str, id: &str) -> Self {
        Self {
            display: display.to_string(),
            folded: normalized(display),
            kind: kind.to_string(),
            id: id.to_string(),
        }
    }
}

/// How many times a read of the name index is tried before the ask goes on
/// without what it could not read.
pub(super) const NAME_READS: u32 = 3;

/// A read of the name index, tried again while it fails: a collision or a busy
/// database must not cost an ask its display names. Without them the person's
/// words go out as they were typed, and a name a tool then answers is a tool
/// value the guard refuses the next request for (the evaluation set of spec
/// 148, `*_open_invoices_ahmet_07`, 2026-12-07).
pub(super) async fn again<T, F, Fut>(mut read: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        match read().await {
            Err(err) if attempt < NAME_READS => {
                tracing::debug!(
                    attempt,
                    code = %err.code,
                    "a display name could not be read; reading it again"
                );
                tokio::time::sleep(crate::db::pause_before(attempt)).await;
            }
            other => return other,
        }
    }
}

/// The display names of the records every company shares and of the records
/// of the companies this request is in (spec 189). A name becomes a reference
/// to its record, so the index knows no record the person may not open.
///
/// Every table is asked for `name`. A table whose `module.toml` names a
/// different display field (`[[similar]] display`: `sample.code`,
/// `kb_article.title`) is asked for that field too. Over-inclusion refuses
/// more, never less; a table without the field answers nothing.
///
/// A name equal to one of the protocol words ([`PROTOCOL_WORDS`]) is left
/// out: it cannot be told apart from the request itself, and one such record
/// would refuse every call. A table that cannot be read is logged and
/// skipped once its reads have been tried again, so a name that cannot be
/// checked never stops the assistant.
///
/// The reads and the fold are bounded by the deadline the caller gives (the
/// platform's read deadline in the product): a large
/// workspace's index must not hold a server thread while every help question
/// and assistant turn waits for it. The fold, the protocol-word check and the
/// deduplication run once, on the blocking pool, and the deduplication is a
/// set lookup rather than a scan of the list read so far.
pub(super) async fn display_names(
    handle: &Handle,
    deadline: std::time::Duration,
) -> Result<Vec<DisplayName>> {
    match tokio::time::timeout(deadline, read_names(handle)).await {
        Ok(names) => names,
        Err(_) => Err(AppError::took_too_long("agents.name_index_timeout")),
    }
}

async fn read_names(handle: &Handle) -> Result<Vec<DisplayName>> {
    let mut asked: Vec<(String, String)> = Vec::new();
    let declared = crate::similar::display_fields();
    for table in again(|| name_tables(handle)).await? {
        let mut fields = vec!["name".to_string()];
        if let Some(field) = declared.get(&table)
            && field != "name"
        {
            fields.push(field.clone());
        }
        // A field name cannot be bound, so anything else than a plain one is
        // not read.
        asked.extend(
            fields
                .into_iter()
                .filter(|field| plain_ident(field))
                .map(|field| (table.clone(), field)),
        );
    }
    // A tagged table is read on the person's company session and the others
    // are not (`company::reading`), so the two never share a request.
    let (tagged, shared): (Vec<_>, Vec<_>) = asked
        .into_iter()
        .partition(|(table, _)| crate::company::tagged(table));
    let mut read: Vec<(String, String, String)> = Vec::new();
    for together in tagged
        .chunks(TABLES_A_REQUEST)
        .chain(shared.chunks(TABLES_A_REQUEST))
    {
        // A request that failed leaves every table of it to be read alone.
        let mut answered = names_in(handle, together)
            .await
            .unwrap_or_default()
            .into_iter();
        for one in together {
            let names = match answered.next() {
                Some(Ok(names)) => Ok(names),
                _ => again(|| names_of(handle, one)).await,
            };
            let (table, field) = one;
            match names {
                Ok(names) => read.extend(
                    names
                        .into_iter()
                        .map(|(display, id)| (display, table.clone(), id)),
                ),
                Err(err) => tracing::warn!(
                    table = %table,
                    field = %field,
                    code = %err.code,
                    "a display name could not be checked"
                ),
            }
        }
    }
    // The fold and the deduplication are work, not waiting: a large index
    // runs on the blocking pool, where it cannot starve the async workers.
    tokio::task::spawn_blocking(move || {
        let mut seen = HashSet::new();
        let mut names = Vec::new();
        for (display, kind, id) in read {
            let name = DisplayName::new(&display, &kind, &id);
            if name.folded.len() >= SHORTEST_NAME
                && !protocol_word(&name.folded)
                && seen.insert(name.clone())
            {
                names.push(name);
            }
        }
        names.sort_by(|left, right| {
            left.kind
                .cmp(&right.kind)
                .then_with(|| left.id.cmp(&right.id))
                .then_with(|| left.display.cmp(&right.display))
        });
        names
    })
    .await
    .map_err(|_| AppError::internal("agents.name_index_task_failed"))
}

/// How many tables one request reads. A workspace has some eight hundred, and a
/// request for each, one after another, was most of an assistant's turn: on a
/// busy server every one of them waits for its place again.
const TABLES_A_REQUEST: usize = 100;

/// The names of one table's field, as (display, id).
type Names = Vec<(String, String)>;

/// One table and field alone, after the request it was part of could not
/// answer for it. Its statement failing is an error, not a table without names.
async fn names_of(handle: &Handle, one: &(String, String)) -> Result<Names> {
    let mut answered = names_in(handle, std::slice::from_ref(one)).await?;
    answered.pop().unwrap_or_else(|| Ok(Names::new()))
}

/// Fields of tables that are read on one connection, as display names, in the
/// order they were asked for; the error of a table whose statement failed. Each
/// table is a bound parameter. A field is a plain identifier from this
/// repository's `module.toml`, never from a caller. Each read carries the
/// platform's database `TIMEOUT`.
async fn names_in(handle: &Handle, asked: &[(String, String)]) -> Result<Vec<Result<Names>>> {
    let Some((first, _)) = asked.first() else {
        return Ok(Vec::new());
    };
    #[cfg(test)]
    REQUESTS.with(|sent| sent.set(sent.get() + 1));
    let (open, companies) = crate::company::bound(handle);
    let timeout = crate::db::read_timeout_clause();
    let mut reads = String::new();
    for (at, (table, field)) in asked.iter().enumerate() {
        let wall = crate::company::wall(table).unwrap_or_else(|| "true".into());
        reads.push_str(&format!(
            "SELECT id, {field} AS display FROM type::table($tables[{at}])
                 WHERE {field} IS NOT NONE AND {field} != '' AND {wall} {timeout};\n"
        ));
    }
    let tables: Vec<String> = asked.iter().map(|(table, _)| table.clone()).collect();
    let mut found = crate::company::reading(handle, first)
        .conn()
        .query(reads)
        .bind(("tables", tables))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    Ok((0..asked.len())
        .map(|at| {
            found
                .take::<Vec<serde_json::Value>>(at)
                .map(named)
                .map_err(AppError::from)
        })
        .collect())
}

#[cfg(test)]
thread_local! {
    /// How many requests for names this thread has sent.
    pub(super) static REQUESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The rows of one table that have both a name and an id.
fn named(rows: Vec<serde_json::Value>) -> Names {
    let mut names = Vec::new();
    for row in rows {
        let Some(name) = row.get("display").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(id) = id_text(row.get("id")) else {
            continue;
        };
        names.push((name.to_string(), id));
    }
    names
}

/// A field name this repository wrote: lowercase letters, digits and underscores.
fn plain_ident(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// A record id as text, whether the driver answers it as a string
/// (`partner:abc`) or as the two fields of a record. The id alone is what a
/// tool's input takes: `type::record('partner', $id)` already knows the table,
/// and a full `partner:abc` there is a record named by a string, not one that
/// exists. It is also what a tool's own answer carries.
fn id_text(value: Option<&serde_json::Value>) -> Option<String> {
    let value = value?;
    if let Some(text) = value.as_str() {
        return Some(
            text.rsplit_once(':')
                .map(|(_, id)| id)
                .unwrap_or(text)
                .to_string(),
        );
    }
    let id = value.get("id")?;
    Some(
        id.as_str()
            .map(str::to_string)
            .unwrap_or_else(|| id.to_string()),
    )
}

/// The tables that have a display name: the workspace's own, never an
/// internal table (`_…`) or one whose name is not a plain identifier.
async fn name_tables(handle: &Handle) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?;
    let info: Option<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let Some(tables) = info
        .as_ref()
        .and_then(|info| info.get("tables"))
        .and_then(serde_json::Value::as_object)
    else {
        return Ok(Vec::new());
    };
    Ok(tables
        .keys()
        .filter(|table| {
            !table.starts_with('_')
                && table
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .cloned()
        .collect())
}
