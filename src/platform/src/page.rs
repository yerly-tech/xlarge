//! Paging, once, for every list in the product.
//!
//! The previous system had 193 list functions and a `LIMIT` in ten of them, so
//! most screens fetched a whole table and filtered in the browser. That works
//! until a tenant has two years of data. Here a list cannot be written without
//! a page, because the type says so.
//!
//! Paging is by key, not by offset: the cursor is the last row seen. A row
//! inserted while someone is reading page three cannot push a row onto page
//! four unseen, and the database never counts past what it returns.
//!
//! The cursor is the **sort key and the id together**, and it has to be both. A
//! list sorted by name whose cursor is only an id asks the database for "the
//! rows after id X" in name order, which is a different set from "the rows
//! after name Y" — so rows repeat and rows vanish, and nobody notices until a
//! workspace has two people called the same thing. This file carried that bug
//! as a warning in a doc comment for a phase: "a cursor can only follow that
//! order", with nothing to enforce it. Now the cursor follows whatever the list
//! sorts on, and the id is the tiebreak that makes the order total.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

/// The largest page anyone may ask for. A caller that wants everything is
/// telling us it will page; this is what stops it from not paging.
pub const MAX_LIMIT: u32 = 200;
pub const DEFAULT_LIMIT: u32 = 50;
/// How many rows one list offers the palette (spec 008). A search this small
/// wants no second page, so it is answered in the index's own order (spec 165).
pub const PALETTE_LIMIT: u32 = 3;
/// How many rows of lists one workspace may have being read at once (spec 176).
///
/// The door already lets sixteen requests of one workspace run (`IN_FLIGHT`).
/// This is one ordinary page, so a workspace reads one page of a list at a
/// time: a run of lists cannot put every row it asks for in the process
/// together, and the next page starts when this one is written. A maximum page
/// takes the whole allowance and is read on its own.
pub const ROWS_IN_FLIGHT: u32 = DEFAULT_LIMIT + 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Page {
    /// Where the previous page stopped. Opaque to a caller: it is handed back
    /// exactly as it was given, and its shape is this file's business.
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    /// A free-text filter, when the list offers one.
    #[serde(default)]
    pub query: Option<String>,
}

impl Page {
    /// The limit to use: what was asked for, clamped, or the default.
    pub fn limit(&self) -> u32 {
        self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
    }

    /// One more than the page size, so a read can tell whether another page
    /// exists without a second query and without counting.
    pub fn probe(&self) -> u32 {
        self.limit() + 1
    }

    /// What somebody typed into a search box, trimmed, or nothing when all
    /// they typed was spaces.
    pub fn searched(&self) -> Option<&str> {
        self.query
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }

    /// `$query`, bound, for a list whose filter names it; nothing otherwise.
    ///
    /// Trimmed only. The fold is `fn::fold_key`, in the database, on both
    /// sides of the comparison — folding here in Rust is how the typed word and
    /// the stored one came apart: Rust lower-cases the Turkish capital dotted I
    /// to an `i` and a combining dot above it, and nobody types that.
    pub fn query_binds(&self) -> Vec<(&'static str, serde_json::Value)> {
        self.searched()
            .map(|text| vec![("query", serde_json::Value::String(text.to_string()))])
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing<T> {
    pub rows: Vec<T>,
    /// Absent when this was the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<T> Listing<T> {
    /// A page of a list read whole — a few hundred rows a workspace sets up
    /// by hand, its series or its schedules — the cursor where it stopped.
    pub fn of_all(rows: Vec<T>, page: &Page) -> Self {
        let from = page
            .cursor
            .as_deref()
            .and_then(|cursor| cursor.parse::<usize>().ok())
            .unwrap_or(0);
        let size = page.limit() as usize;
        let next_cursor = (rows.len() > from + size).then(|| (from + size).to_string());
        Self {
            rows: rows.into_iter().skip(from).take(size).collect(),
            next_cursor,
        }
    }

    /// Build a listing from one row more than the page size.
    ///
    /// `cursor_of` says where a row sits in the order, which is its sort value
    /// and its id together. A list sorted by its own id passes
    /// `Cursor::by_id`.
    pub fn from_probe(mut rows: Vec<T>, page: &Page, cursor_of: impl Fn(&T) -> Cursor) -> Self {
        let limit = page.limit() as usize;
        if rows.len() > limit {
            rows.truncate(limit);
            let next_cursor = rows.last().map(|row| cursor_of(row).encode());
            Self { rows, next_cursor }
        } else {
            Self {
                rows,
                next_cursor: None,
            }
        }
    }
}

/// Where a list answer is written when the door is streaming it (spec 176).
#[derive(Clone)]
struct Sink {
    page: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    /// The row allowance is held until the answer has been written, not just
    /// until the database has returned the rows: the next list of the same
    /// workspace waits for this one to finish.
    rows: Arc<std::sync::Mutex<Option<tokio::sync::OwnedSemaphorePermit>>>,
    /// How many `registry` calls are on the stack. The door's call is one.
    /// A call it makes (the palette asking every list) is another, and that
    /// inner list must come back as a value the caller can read. Writing it
    /// into this page would replace the outer answer.
    depth: Arc<std::sync::atomic::AtomicUsize>,
}

/// Held for one `registry` call. The outermost call may stream its list; a
/// call inside it gets the list as a value.
pub struct Entered {
    depth: Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for Entered {
    fn drop(&mut self) {
        self.depth.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Mark one call. Nothing, when the door is not streaming this task.
pub fn enter_call() -> Option<Entered> {
    let Ok(sink) = SINK.try_with(Clone::clone) else {
        return None;
    };
    sink.depth.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Some(Entered { depth: sink.depth })
}

fn streaming(sink: &Sink) -> bool {
    sink.depth.load(std::sync::atomic::Ordering::Acquire) <= 1
}

tokio::task_local! {
    /// Set by the door for the length of one action call. A list answer
    /// written through [`answer`] goes here instead of into a
    /// `serde_json::Value`; every other call leaves it unset and builds the
    /// value as it always did.
    static SINK: Sink;
}

/// Run `future` with a list answer's page captured for the door. `Some` means
/// a list answer used the sink; the bytes are its page.
pub async fn with_sink<F, T>(future: F) -> (T, Option<Vec<u8>>)
where
    F: std::future::Future<Output = T>,
{
    let sink = Sink {
        page: Arc::new(std::sync::Mutex::new(None)),
        rows: Arc::new(std::sync::Mutex::new(None)),
        depth: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let held = Arc::clone(&sink.page);
    let answer = SINK.scope(sink, future).await;
    let page = held
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    (answer, page)
}

/// The answer to a list action: one page, written into one bounded buffer when
/// the door is streaming it, or built as a value for an agent, an export or a
/// test.
///
/// The rows are serialized straight into the page, so the page is never built
/// twice: what is held is the page's own bytes, not a tree of a
/// `serde_json::Value` per row.
pub async fn answer<T: Serialize>(listing: Listing<T>) -> Result<serde_json::Value> {
    let Ok(sink) = SINK.try_with(Clone::clone) else {
        return serde_json::to_value(listing).map_err(|_| AppError::internal("action.bad_output"));
    };
    // A list asked by another action (the palette) is part of that action's
    // answer, not a page of its own.
    if !streaming(&sink) {
        return serde_json::to_value(listing).map_err(|_| AppError::internal("action.bad_output"));
    }
    let mut page = Vec::with_capacity(crate::json_out::CHUNK);
    serde_json::to_writer(&mut page, &listing)
        .map_err(|_| AppError::internal("action.bad_output"))?;
    *sink
        .page
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(page);
    Ok(serde_json::Value::Null)
}

/// Clear the named keys in the page the door is streaming, when there is one.
///
/// The registry hides those keys on the value a read returns. A list written
/// through [`answer`] is bytes by then, and the value the registry holds is
/// null, so the same keys are cleared here. A role that must not see a field
/// does not see it in the streamed page either.
pub fn hide_in_the_page(fields: &[String]) {
    let Ok(sink) = SINK.try_with(Clone::clone) else {
        return;
    };
    let mut guard = sink
        .page
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(page) = guard.as_mut() else {
        return;
    };
    if !crate::json_out::hide_keys(page, fields) {
        *guard = None;
    }
}

/// What a sort key is, so that the cursor can be compared against it.
///
/// A cursor crosses the wire as text, and a column does not. Comparing the text
/// `"2026-09-17T00:00:00Z"` against a `datetime` column matches nothing and says
/// nothing — an empty page reads exactly like the end of the list. So the kind
/// is declared and the comparison is cast to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Text,
    Number,
    Time,
    /// The record's own key, where the list sorts by `id`.
    ///
    /// Its own variant because `id` is the one column that is not what the
    /// projection makes of it: `record::id(id) AS id` gives the caller a
    /// string, and `id` inside the query is still a record link. Comparing the
    /// one against the other is never true, so the page after the first comes
    /// back empty and the list quietly ends. It did, in the first version of
    /// this file, and the test that found it is the one for the case that used
    /// to be the only case.
    Id,
    /// A column that *is* the record's own key, sorted as a plain value:
    /// `alert_rule` and `job` are `table:key`, and their projection selects
    /// `key` rather than an id.
    Key,
}

impl SortKey {
    /// The cursor value, cast to what the column holds.
    fn cast(self, table: &str) -> String {
        match self {
            SortKey::Text | SortKey::Key => "$after".to_string(),
            SortKey::Number => "type::decimal($after)".to_string(),
            SortKey::Time => "type::datetime($after)".to_string(),
            SortKey::Id => format!("type::record('{table}', $after)"),
        }
    }

    /// Whether a cursor could have come from a row of this list.
    ///
    /// A cursor is opaque text a caller hands back, and a caller can hand back
    /// anything: a stale bookmark, a truncated copy, something typed. The shape
    /// check in `decode` only says the length prefix parses, so `"3:abc"` or
    /// `"1:x"` got through and reached the database as
    /// `type::record('app_user', '')` or `type::datetime('abc')` — refused
    /// there, and answered to the caller as a 500 carrying a database sentence
    /// about record ids. A made-up cursor is the caller's mistake and deserves
    /// `page.bad_cursor`, which is what the refusal was written to say.
    fn fits(self, cursor: &Cursor) -> bool {
        if cursor.id.is_empty() {
            return false;
        }
        let Some(sort) = &cursor.sort else {
            // A row whose sort column is empty. Nothing is cast, so there is
            // nothing here that could fail in the database.
            return true;
        };
        match self {
            // The projection's `id` and the cursor's are the same thing, and
            // `Cursor::by_id` is the only way one of these is made.
            SortKey::Id => !sort.is_empty() && sort == &cursor.id,
            SortKey::Key | SortKey::Text => true,
            SortKey::Number => sort.parse::<rust_decimal::Decimal>().is_ok(),
            SortKey::Time => sort.parse::<chrono::DateTime<chrono::Utc>>().is_ok(),
        }
    }

    /// Whether two rows can share this sort value.
    ///
    /// When they cannot, the order is already total and the id tiebreak is not
    /// only unnecessary but wrong: SurrealDB refuses `ORDER BY key, id` on a
    /// projection that does not select `id`, and a list keyed by its own key
    /// has no reason to select one.
    fn is_unique(self) -> bool {
        matches!(self, SortKey::Id | SortKey::Key)
    }
}

/// Where a list reads from.
///
/// **Every piece of query text here is `&'static str`, and that is the whole
/// guarantee.** These fields are spliced into the query body, so if one of them
/// could hold a `String` a module could put a caller's words into it —
/// `format!("name CONTAINS '{typed}'")` — and that batch could carry `USE DB`
/// into another workspace's database. A `String` does not become a
/// `&'static str`, so that line does not compile: the boundary is kept by the
/// type rather than by a scan that has to recognise every shape somebody might
/// write. `filter` was a plain `&[&str]` with a doc comment asking callers to
/// be careful, and a doc comment is not a guarantee.
pub struct Source<'a> {
    pub table: &'static str,
    /// The projection. It has to select `order_by`.
    pub fields: &'static str,
    /// The field the list is sorted by, as the projection names it: `id`,
    /// `code`, `name`, `created_at`. The id is always the tiebreak after it, so
    /// the order is total and a cursor can land in the middle of a run of equal
    /// values without repeating or losing one.
    pub order_by: &'static str,
    /// What kind of value `order_by` holds.
    pub sort_key: SortKey,
    /// Newest first for what accumulates, where the last thing added is what a
    /// person is looking for; oldest or alphabetical first otherwise.
    pub newest_first: bool,
    /// Conditions every row on every page meets, joined with AND.
    ///
    /// A slice of literals rather than one string, because a list has more than
    /// one reason to narrow — archived rows, a search box, one person's own
    /// work — and building the string in the caller is how each module ends up
    /// with its own paging again. Every element is a literal in the caller's
    /// source, so what reaches the query is still only what this code wrote;
    /// the values in them travel through `binds`.
    pub filter: &'a [&'static str],
}

/// Where a page stopped: the sort value and the id, together.
///
/// Length-prefixed rather than separated by a character, because a sort value is
/// a person's text and any separator chosen would one day be in somebody's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    /// The row's sort value, or `None` where the column is empty for that row.
    ///
    /// `None` is not the empty string, and the difference is the whole reason
    /// this is an `Option`. In SurrealDB `NONE < ''` is **true** and
    /// `NONE > ''` is **false**, so a cursor that stood in for an absent value
    /// with `""` asked for "the rows after the empty string" — which, going up,
    /// silently dropped every row whose column was empty, and going down
    /// matched them for ever. An empty list of the missing ones looks exactly
    /// like a complete list.
    pub sort: Option<String>,
    pub id: String,
}

impl Cursor {
    /// A row whose sort key is its own id: the common case, and the only one
    /// the product had before lists could sort by anything else.
    pub fn by_id(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            sort: Some(id.clone()),
            id,
        }
    }

    /// A row sorted by a value it has.
    pub fn at(sort: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            sort: Some(sort.into()),
            id: id.into(),
        }
    }

    /// A row whose sort column is empty.
    pub fn absent(id: impl Into<String>) -> Self {
        Self {
            sort: None,
            id: id.into(),
        }
    }

    /// `{len}:{id}{sort}`, and `-{len}:{id}` where the sort value is absent.
    ///
    /// The minus is what carries "there was no value here" across the wire. It
    /// cannot be confused with a value, because a length is never negative.
    pub fn encode(&self) -> String {
        match &self.sort {
            Some(sort) => format!("{}:{}{}", self.id.len(), self.id, sort),
            None => format!("-{}:{}", self.id.len(), self.id),
        }
    }

    pub fn decode(text: &str) -> Result<Self> {
        let bad = || AppError::new("page.bad_cursor").on_field("cursor");
        let (len, rest) = text.split_once(':').ok_or_else(bad)?;
        if let Some(len) = len.strip_prefix('-') {
            let len: usize = len.parse().map_err(|_| bad())?;
            let id = rest.get(..len).ok_or_else(bad)?;
            if rest.len() != len {
                return Err(bad());
            }
            return Ok(Self::absent(id));
        }
        let len: usize = len.parse().map_err(|_| bad())?;
        // `get`, not `[..len]`. The length counts bytes and the text came in a
        // request, so it can name a position inside a letter — and slicing
        // there panics. A panic in a request handler is not a 400, it is no
        // reply at all: the connection drops and the caller sees nothing.
        let id = rest.get(..len).ok_or_else(bad)?;
        let sort = rest.get(len..).ok_or_else(bad)?;
        Ok(Self {
            id: id.to_string(),
            sort: Some(sort.to_string()),
        })
    }
}

/// Whether a projection really selects a column, rather than merely containing
/// its letters.
///
/// `fields.contains(order_by)` matched anywhere: ordering by `code` passed
/// against a projection selecting `barcode` and `customs_code`, ordering by
/// `at` passed against `created_at`, and the id tiebreak passed against
/// `valid_from`. So the assertion whose whole job is to turn SurrealDB's
/// "Missing order idiom" parse error into a sentence a person can act on did
/// not fire for the near misses it was written for — and the query then failed
/// in the database and reached somebody as a 500.
///
/// A projection is a comma-separated list, and what each part selects is what
/// follows its `AS`, or the part itself.
fn selects(fields: &str, name: &str) -> bool {
    fields.split(',').any(|part| {
        let part = part.trim();
        let selected = match part.rsplit_once(" AS ") {
            Some((_, alias)) => alias.trim(),
            None => part,
        };
        selected == name
    })
}

/// One page of a table, by key.
///
/// Every list action reads through this, so a list that forgets to page is a
/// list that does not compile rather than one that works until a workspace has
/// two years of data. Four of the six list actions ignored the page they were
/// given and read their whole table; one of them ran on every download.
pub async fn read<T: SurrealValue>(
    handle: &Handle,
    source: Source<'_>,
    page: &Page,
    binds: Vec<(&'static str, serde_json::Value)>,
    cursor_of: impl Fn(&T) -> Cursor,
) -> Result<Listing<T>> {
    read_with(handle, source, page, binds, cursor_of, ReadMode::Default).await
}

/// A company-filtered page whose projection joins a table a record session may
/// not read. The company predicate and binds still apply, on the editor connection.
pub async fn read_editor<T: SurrealValue>(
    handle: &Handle,
    source: Source<'_>,
    page: &Page,
    binds: Vec<(&'static str, serde_json::Value)>,
    cursor_of: impl Fn(&T) -> Cursor,
) -> Result<Listing<T>> {
    read_with(handle, source, page, binds, cursor_of, ReadMode::Editor).await
}

/// Keep cursor ordering even on small search pages.
pub(crate) async fn read_ordered<T: SurrealValue>(
    handle: &Handle,
    source: Source<'_>,
    page: &Page,
    binds: Vec<(&'static str, serde_json::Value)>,
    cursor_of: impl Fn(&T) -> Cursor,
) -> Result<Listing<T>> {
    read_with(handle, source, page, binds, cursor_of, ReadMode::Ordered).await
}

/// Prepare shared values once inside the same statement as an ordered page.
pub(crate) async fn read_prepared<T: SurrealValue>(
    handle: &Handle,
    source: Source<'_>,
    page: &Page,
    binds: Vec<(&'static str, serde_json::Value)>,
    prepare: &'static str,
    cursor_of: impl Fn(&T) -> Cursor,
) -> Result<Listing<T>> {
    read_with(
        handle,
        source,
        page,
        binds,
        cursor_of,
        ReadMode::Prepared(prepare),
    )
    .await
}

enum ReadMode {
    Default,
    Editor,
    Ordered,
    Prepared(&'static str),
}

async fn read_with<T: SurrealValue>(
    handle: &Handle,
    source: Source<'_>,
    page: &Page,
    binds: Vec<(&'static str, serde_json::Value)>,
    cursor_of: impl Fn(&T) -> Cursor,
    mode: ReadMode,
) -> Result<Listing<T>> {
    let direction = if source.newest_first { "DESC" } else { "ASC" };
    let beyond = if source.newest_first { "<" } else { ">" };
    let mut conditions: Vec<String> = source.filter.iter().map(|f| format!("({f})")).collect();
    let cursor = page.cursor.as_deref().map(Cursor::decode).transpose()?;
    if let Some(at) = &cursor
        && !source.sort_key.fits(at)
    {
        return Err(AppError::new("page.bad_cursor").on_field("cursor"));
    }
    if let Some(at) = &cursor {
        // The sort value first, then the id where the sort values are equal.
        // Both halves, or a run of rows that sort the same is a page boundary
        // that moves: one of them comes back on the next page and one of them
        // never does.
        let after = source.sort_key.cast(source.table);
        // Positional, and every argument a name `WRITTEN_BY_THE_CODE` already
        // vouches for. Named arguments read better and the tenant-boundary scan
        // sees both the brace and the binding, so a new name there is a new
        // thing to argue for; these are the same values under the same names
        // they have been checked under.
        let id_after = format!("id {beyond} type::record('{}', $after_id)", source.table);
        match (&at.sort, source.sort_key.is_unique()) {
            // A sort key that cannot repeat and cannot be absent: the value
            // alone is a total order.
            (Some(_), true) => {
                conditions.push(format!("{} {beyond} {after}", source.order_by));
            }
            // The ordinary case: the value, then the id inside a run of equal
            // values. Rows whose column is empty are dealt with by the arm
            // below and by the `NONE` half here.
            //
            // `NONE` sorts **before** every value in SurrealDB — measured, not
            // assumed: `NONE < ''` is true. So going up the empty rows are
            // already behind us and nothing more is needed; going down they are
            // still to come, and leaving them out is how a descending list lost
            // every one of them.
            (Some(_), false) => {
                let mut arm = format!(
                    "({} {beyond} {after} OR ({} = {after} AND {id_after}))",
                    source.order_by, source.order_by,
                );
                if source.newest_first {
                    arm = format!("({arm} OR {} IS NONE)", source.order_by);
                }
                conditions.push(arm);
            }
            // The previous page stopped on a row whose column is empty.
            //
            // This is the case the cursor could not even say before: an absent
            // value was stood in for by `""`, and `NONE > ''` is false, so
            // going up every remaining empty row was silently dropped and the
            // list looked complete. Going down, `NONE < ''` is true for all of
            // them, so the same page came back for ever.
            (None, _) => {
                let arm = if source.newest_first {
                    // Empty rows are last, so what is left is the empty rows
                    // after this one and nothing else.
                    format!("({} IS NONE AND {id_after})", source.order_by)
                } else {
                    // Empty rows are first: the rest of them, then everything
                    // that has a value.
                    format!(
                        "(({} IS NONE AND {id_after}) OR {} IS NOT NONE)",
                        source.order_by, source.order_by,
                    )
                };
                conditions.push(arm);
            }
        }
    }
    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    // A company-filtered page names `$xl_open`. That page is read on the
    // person's company session, so the database rule applies as well as the
    // predicate (spec 189). A page that joins a table hidden from that session
    // uses read_editor; any other page stays on the editor connection.
    let reading = if !matches!(mode, ReadMode::Editor) && where_clause.contains("$xl_open") {
        handle.company_read()
    } else {
        handle.clone()
    };
    // The id tiebreak, and only where the sort value can repeat. SurrealDB
    // refuses an `ORDER BY` idiom the projection does not select, so a list
    // sorted by a column that is its own key does not ask for one — and a list
    // sorted by anything else has to select `id`, because that is what makes the
    // order total and the cursor able to land inside a run of equal values.
    // SurrealDB refuses an `ORDER BY` idiom the projection does not select, and
    // says so as a parse error with the whole query in it. A list is easier to
    // fix from a sentence: the sort key has to be selected, even where it is a
    // folded key the caller never reads — `SELECT …, sku_key` next to
    // `ORDER BY sku_key` — and a type that does not have the field ignores it.
    debug_assert!(
        selects(source.fields, source.order_by),
        "a list sorted by `{}` has to select it: SELECT {} FROM {} does not, and the \
         database refuses an ORDER BY over a field the projection left out",
        source.order_by,
        source.fields,
        source.table
    );
    let tiebreak = if source.sort_key.is_unique() {
        String::new()
    } else {
        debug_assert!(
            selects(source.fields, "id"),
            "a list sorted by {} needs `id` in its projection too: the id is the \
             tiebreak that makes the order total",
            source.order_by
        );
        format!(", id {direction}")
    };
    // A search is answered by its index, and that index already knows the
    // rows. Asking the database to sort every match by the list's browsing
    // order first makes a word that matches a hundred thousand rows read and
    // sort all of them before the palette's three (spec 165). The palette's
    // first page is therefore the index's own order, and it has no next
    // cursor: a later page would order by a sort key the first page never
    // used. A list's own search box is not the palette: a person asking for
    // the next page of what they found has to get it, so a page larger than
    // the palette's keeps the list's order and its cursor (spec 008).
    let searching = !matches!(mode, ReadMode::Ordered | ReadMode::Prepared(_))
        && page.searched().is_some()
        && cursor.is_none()
        && page.limit() <= PALETTE_LIMIT;
    let timeout = crate::db::read_timeout_clause();
    let prepare = match mode {
        ReadMode::Prepared(prepare) => Some(prepare),
        _ => None,
    };
    let mut query = if searching {
        reading.conn().query(format!(
            "SELECT {} FROM {} {where_clause} LIMIT $limit {timeout}",
            source.fields, source.table,
        ))
    } else if source.sort_key == SortKey::Id && source.order_by == "id" {
        reading.conn().query(id_page(
            &source,
            &where_clause,
            direction,
            &timeout,
            prepare,
        ))
    } else {
        reading.conn().query(format!(
            "SELECT {} FROM {} {where_clause} ORDER BY {} {direction}{tiebreak} LIMIT $limit {timeout}",
            source.fields,
            source.table,
            source.order_by,
        ))
    };
    query = query.bind(("limit", page.probe()));
    if let Some(cursor) = cursor {
        // `$after` is only named by the arms that have a value; the absent arm
        // asks `IS NONE` instead. Binding it anyway is harmless and keeps the
        // two branches from having to agree about what was bound.
        query = query
            .bind(("after", cursor.sort.unwrap_or_default()))
            .bind(("after_id", cursor.id));
    }
    for (name, value) in binds {
        query = query.bind((name, value));
    }
    // The page's rows are the workspace's share of list memory until they have
    // been read and turned into the answer (spec 176). The permit is kept in
    // the sink until the answer has been written, so the next list of this
    // workspace waits for this one to finish.
    let _rows = match SINK.try_with(Clone::clone) {
        Ok(sink) if streaming(&sink) => {
            let held = handle.list_rows(page.probe()).await?;
            *sink
                .rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(held);
            None
        }
        _ => Some(handle.list_rows(page.probe()).await?),
    };
    let mut response = query.await.map_err(AppError::from)?;
    let rows: Vec<T> = response.take(0).map_err(AppError::from)?;
    let mut listing = Listing::from_probe(rows, page, cursor_of);
    if searching {
        listing.next_cursor = None;
    }
    Ok(listing)
}

// Sorting by the projected string (record::id(id) AS id) sorts the
// whole result. Order by the record itself so the scan can stop at the
// probe. OMIT keeps this private sort column out of every response.
// `prepare` is the code's own words, and `&'static str` is what says so: the
// parameters a page works out once, ahead of its rows.
fn id_page(
    source: &Source<'_>,
    filter: &str,
    direction: &str,
    timeout: &str,
    prepare: Option<&'static str>,
) -> String {
    let page = format!(
        "SELECT {}, id AS __page_id OMIT __page_id FROM {} {filter} ORDER BY __page_id {direction} LIMIT $limit {timeout}",
        source.fields, source.table
    );
    match prepare {
        Some(prepare) => format!("RETURN {{ {prepare} RETURN {page}; }}"),
        None => page,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_id_page_stops_at_the_probe_in_both_directions() -> Result<()> {
        use crate::db::{Db, TenantId};
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        handle
            .conn()
            .query("DEFINE TABLE sample SCHEMALESS")
            .await?
            .check()?;
        for direction in ["ASC", "DESC"] {
            let source = Source {
                table: "sample",
                fields: "record::id(id) AS id",
                order_by: "id",
                sort_key: SortKey::Id,
                newest_first: direction == "DESC",
                filter: &[],
            };
            let query = id_page(&source, "", direction, "", None);
            assert_eq!(
                id_page(&source, "", direction, "", Some("LET $who = 1;")),
                format!("RETURN {{ LET $who = 1; RETURN {query}; }}"),
                "a prepared page is the same page, and stops at the same probe"
            );
            let plan: Option<String> = handle
                .conn()
                .query(format!("EXPLAIN {query}"))
                .bind(("limit", 51u32))
                .await?
                .take(0)?;
            let plan = plan.unwrap();
            assert!(
                !plan.contains("Sort")
                    && plan
                        .lines()
                        .any(|line| line.contains("TableScan") && line.contains("limit: $limit")),
                "{plan}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_limit_is_clamped_not_trusted() {
        let page = Page {
            limit: Some(10_000),
            ..Page::default()
        };
        assert_eq!(page.limit(), MAX_LIMIT);
        let page = Page {
            limit: Some(0),
            ..Page::default()
        };
        assert_eq!(page.limit(), 1);
        assert_eq!(Page::default().limit(), DEFAULT_LIMIT);
    }

    #[test]
    fn a_full_probe_yields_a_cursor_and_a_short_one_does_not() {
        let page = Page {
            limit: Some(2),
            ..Page::default()
        };
        let full = Listing::from_probe(vec!["a", "b", "c"], &page, |r| Cursor::by_id(*r));
        assert_eq!(full.rows, vec!["a", "b"]);
        assert_eq!(
            full.next_cursor.as_deref(),
            Some("1:bb"),
            "the cursor carries the id and the sort value it stopped at"
        );

        let short = Listing::from_probe(vec!["a"], &page, |r| Cursor::by_id(*r));
        assert_eq!(short.rows, vec!["a"]);
        assert!(short.next_cursor.is_none(), "the last page has no cursor");
    }

    #[test]
    fn a_cursor_survives_a_sort_value_that_looks_like_a_cursor() {
        // A separator would one day be in somebody's name, so there is none.
        for (sort, id) in [
            ("Acme", "01ABCDEF"),
            ("3:xyz", "01ABCDEF"),
            ("", "01ABCDEF"),
            ("a:b:c", "k"),
            ("2026-09-17T00:00:00Z", "01H"),
            // The length is in bytes, so a name with a letter wider than one
            // byte has to survive the round trip as well as an ASCII one.
            ("Crème", "01ABCDEF"),
            ("Ångstrøm", "é"),
        ] {
            let cursor = Cursor::at(sort, id);
            assert_eq!(
                Cursor::decode(&cursor.encode()).expect("round trip"),
                cursor
            );
        }

        // And a row whose sort column is empty, which is a different thing from
        // one whose sort value is the empty string. Both are in the list above;
        // the two must not decode to each other, or the paging condition picks
        // the wrong arm and a list loses rows.
        let absent = Cursor::absent("01ABCDEF");
        assert_eq!(
            Cursor::decode(&absent.encode()).expect("round trip"),
            absent
        );
        assert_ne!(absent, Cursor::at("", "01ABCDEF"));
        assert_ne!(absent.encode(), Cursor::at("", "01ABCDEF").encode());
    }

    /// A projection selects a column, rather than merely containing its
    /// letters.
    ///
    /// `fields.contains(order_by)` matched anywhere, so ordering by `code`
    /// passed against a projection selecting `barcode` and `customs_code`, and
    /// the assertion whose job is to turn SurrealDB's "Missing order idiom"
    /// parse error into a sentence a person can act on did not fire for the
    /// near misses it was written for.
    #[test]
    fn a_projection_selects_a_column_rather_than_containing_its_letters() {
        const PRODUCTS: &str =
            "record::id(id) AS id, sku, sku_key, name, barcode, customs_code, created_at";
        for selected in [
            "id",
            "sku",
            "sku_key",
            "barcode",
            "customs_code",
            "created_at",
        ] {
            assert!(selects(PRODUCTS, selected), "{selected} is selected");
        }
        for near_miss in ["code", "at", "key", "custom", "name2", "valid_from"] {
            assert!(
                !selects(PRODUCTS, near_miss),
                "{near_miss} is not selected, it only appears inside something that is"
            );
        }
        // And an alias is what counts, not what it was made from.
        assert!(selects("record::id(id) AS id", "id"));
        assert!(!selects("record::id(id) AS id", "record::id(id)"));
    }

    /// A cursor that is shaped right and means nothing is refused, not sent to
    /// the database.
    ///
    /// `decode` only checks the length prefix, so `"3:abc"` and `"1:x"` got
    /// through to `type::record('app_user', '')` and `type::datetime('abc')` —
    /// refused there, and answered to the caller as a 500 carrying a database
    /// sentence about record ids. A stale bookmark did that.
    #[test]
    fn a_cursor_shaped_right_but_meaning_nothing_is_refused_by_its_sort_key() {
        let made_up = [
            // An id list: the cursor's two halves are one value, so these two
            // disagreeing means it did not come from a row of this list.
            (SortKey::Id, Cursor::at("abc", "xyz")),
            (SortKey::Id, Cursor::at("", "abc")),
            // A date list, and a cursor that is not a date.
            (SortKey::Time, Cursor::at("abc", "01ABC")),
            (SortKey::Time, Cursor::at("", "01ABC")),
            // A number list, and a cursor that is not a number.
            (SortKey::Number, Cursor::at("twelve", "01ABC")),
            // No id at all: it is spliced into `type::record`.
            (SortKey::Text, Cursor::at("Acme", "")),
        ];
        for (kind, cursor) in made_up {
            assert!(
                !kind.fits(&cursor),
                "{kind:?} must refuse {cursor:?} rather than hand it to the database"
            );
        }

        let real = [
            (SortKey::Id, Cursor::by_id("01ABCDEF")),
            (SortKey::Text, Cursor::at("Acme", "01ABCDEF")),
            (SortKey::Key, Cursor::at("invoice", "invoice")),
            (SortKey::Number, Cursor::at("12.5", "01ABCDEF")),
            (
                SortKey::Time,
                Cursor::at("2026-09-17T00:00:00Z", "01ABCDEF"),
            ),
            // A row whose sort column is empty casts nothing, so there is
            // nothing here that could fail in the database.
            (SortKey::Time, Cursor::absent("01ABCDEF")),
        ];
        for (kind, cursor) in real {
            assert!(kind.fits(&cursor), "{kind:?} must accept {cursor:?}");
        }
    }

    #[test]
    fn a_cursor_a_caller_made_up_is_refused_rather_than_guessed_at() {
        for text in [
            "", "nonsense", "x:abc", "99:short",
            // The length is a count of bytes and the cursor is text somebody
            // posted, so it can name a position inside a letter. Slicing there
            // panics; a panic in a request handler is no HTTP reply at all,
            // which is worse than the refusal the caller came for.
            "1:ä", "2:aäa", "1:😀",
        ] {
            let err = Cursor::decode(text).expect_err("{text} must be refused");
            assert_eq!(err.code, "page.bad_cursor");
            assert_eq!(err.field.as_deref(), Some("cursor"));
        }
    }

    /// A streamed list is null to the caller of [`answer`] and bytes in the
    /// sink. Hiding a field clears it in those bytes, which is what a role
    /// that may not see the field is sent.
    #[tokio::test]
    async fn a_streamed_page_hides_a_field_the_same_way_a_value_does() {
        let listing = Listing {
            rows: vec![serde_json::json!({
                "id": "1",
                "name": "Ayse Kaya",
                "taxNumber": "10000000146",
            })],
            next_cursor: None,
        };
        let (value, page) = with_sink(async {
            let value = answer(listing).await.expect("written");
            hide_in_the_page(&["taxNumber".to_string()]);
            value
        })
        .await;
        assert!(value.is_null(), "a streamed list is not a second value");
        let page = page.expect("the page");
        let parsed: serde_json::Value = serde_json::from_slice(&page).expect("json");
        assert!(parsed["rows"][0]["taxNumber"].is_null(), "{parsed}");
        assert_eq!(parsed["rows"][0]["name"], "Ayse Kaya");
    }

    /// The palette asks every list from inside the search. Those lists are
    /// values the search reads. Only the search's own answer, if it were a
    /// list, would be the streamed page.
    #[tokio::test]
    async fn a_list_asked_inside_another_call_comes_back_as_a_value() {
        let (outer, page) = with_sink(async {
            let _door = enter_call().expect("the door's call");
            let inner = {
                let _nested = enter_call().expect("the call the search makes");
                answer(Listing {
                    rows: vec!["nested"],
                    next_cursor: None,
                })
                .await
                .expect("the inner list")
            };
            assert_eq!(inner["rows"][0], "nested");
            answer(Listing {
                rows: vec!["outer"],
                next_cursor: None,
            })
            .await
            .expect("the outer list")
        })
        .await;
        assert!(outer.is_null(), "the door's list is the page, not a value");
        let parsed: serde_json::Value =
            serde_json::from_slice(&page.expect("the outer page")).expect("json");
        assert_eq!(parsed["rows"][0], "outer");
        assert!(!parsed.to_string().contains("nested"));
    }
}
