//! Something that happened, written down so that whoever cares can find out.
//!
//! A hook is one module reaching into another module's call, synchronously, and
//! able to refuse it. An event is the opposite arrangement: the module that did
//! something says so and carries on, and the modules that care read it later.
//! Neither can replace the other — a rule that must stop a write is a hook, and
//! work that must not make the write wait is an event.
//!
//! The rows live in the workspace's own database, in an outbox, rather than
//! being delivered as they are raised. Three reasons, all of them from the
//! previous system:
//!
//! - A subscriber that is slow or broken must not make the write that caused
//!   the event slow or broken. Here it cannot: nothing is delivered inside the
//!   call.
//! - A subscriber that fails has to be retried, and a retry needs the event to
//!   still exist. Here it does, with the attempt count on it.
//! - A workspace's takeout has to carry what is still owed. Here it does,
//!   because the outbox is one of its tables.
//!
//! **What is not true yet, said plainly.** `publish` writes the row in its own
//! statement, after the write that caused it. A process that dies in between
//! loses the event. That is the one thing an outbox is famous for preventing,
//! and it is not prevented here: making it so means the event row and the row
//! that caused it going in as one statement, which is what `statement()` is for
//! — a module that cannot afford to lose an event puts it inside its own
//! `Handle::guarded` body. `an_event_published_beside_a_write_is_not_inside_it`
//! measures the gap on every run so that nobody has to remember it.

use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};

tokio::task_local! {
    /// Depth of the script run that is causing this task's writes (spec 136).
    static SCRIPT_DEPTH: u32;
}

/// Run `fut` as a script at this depth, so events it raises carry it.
pub async fn as_script_depth<F, T>(depth: u32, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    SCRIPT_DEPTH.scope(depth, fut).await
}

/// Depth of the script run on this task. Zero when this task is not a script.
pub fn script_depth() -> u32 {
    SCRIPT_DEPTH.try_with(|d| *d).unwrap_or(0)
}

fn current_depth() -> i64 {
    i64::from(script_depth())
}

/// Where events wait for whoever cares.
pub const OUTBOX: &str = "_outbox";

/// Every event this build raises. A script may subscribe only to one of these.
///
/// A dotted name that is not here is not an event. The server declares this
/// list on the registry. `books.entry_due` and `erasure.done` are written by
/// the platform; the others are the modules' announces and statements.
pub const RAISED: &[&str] = &[
    "books.entry_due",
    "erasure.done",
    "invoice.issued",
    "lab_results.entered",
    "lab_results.out_of_spec",
    "sales.quote_accepted",
    "stock.received",
    "website.discount_unspent",
];

/// How many events one pass of the drain takes at a time. A pass that took the
/// whole outbox would hold a transaction open across an import.
pub const PAGE: usize = 500;

/// How long a drain holds the events it claimed.
///
/// Long enough that a slow subscriber is not overtaken, short enough that a
/// server killed mid-pass does not hold its events until somebody notices. The
/// same reasoning as `job`'s lease, and the same shape.
pub const LEASE_MINUTES: u32 = 5;

/// How many times a subscriber is asked again before the event is set aside.
/// Five, because a subscriber that has failed five times is not going to be
/// fixed by a sixth ask, and an outbox that retries for ever is one nobody
/// notices is stuck.
pub const ATTEMPTS: i64 = 5;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
pub struct Event {
    pub id: String,
    /// `<module>.<what_happened>`, in the past tense: `stock.received`.
    pub name: String,
    pub payload: serde_json::Value,
    pub at: chrono::DateTime<chrono::Utc>,
    pub attempts: i64,
    /// Which subscribers have already had it, by name. Delivery is recorded per
    /// subscriber, not per event: see the field's own comment in the schema.
    pub delivered: Vec<String>,
    pub delivered_at: Option<chrono::DateTime<chrono::Utc>>,
    pub last_error: Option<String>,
    /// How many script runs already sit behind this event (spec 136): a run
    /// started by an event a script raised is refused past three.
    #[serde(default)]
    pub script_depth: i64,
    #[serde(skip)]
    asked_by: Option<Vec<String>>,
    #[serde(skip)]
    approval_chain: Option<Vec<String>>,
    #[serde(skip)]
    triggered_by: Option<String>,
    #[serde(skip)]
    unknown_origin: Option<bool>,
}

/// What a module runs when something it cares about has happened.
///
/// It cannot refuse anything and nobody is waiting for it: by the time it runs,
/// the write that caused the event is long committed and its caller has been
/// answered. What it may do is fail, and then be asked again.
pub type SubscriberResult = std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>;
pub type SubscriberHandler = fn(Ctx, Event) -> SubscriberResult;

#[derive(Clone)]
pub struct SubscriberDef {
    /// `<module>.<what_it_does>`, unique across the build.
    pub name: &'static str,
    /// The event it listens for.
    pub event: &'static str,
    /// One line, in English, for whoever is reading why an outbox row is stuck.
    pub summary: &'static str,
    pub handler: SubscriberHandler,
}

impl std::fmt::Debug for SubscriberDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubscriberDef")
            .field("name", &self.name)
            .field("event", &self.event)
            .finish()
    }
}

/// The payload, if it is something the outbox can hold.
///
/// `payload` is `TYPE object FLEXIBLE`, so a string, a number, an array or null
/// is refused by the database — and refused *late*. Beside a write that is
/// merely slower for it; **inside** a module's `Handle::guarded` body, which is
/// where the contract tells a module to put an event it cannot afford to lose,
/// the same refusal rolls the caller's own write back. The doc above `publish`
/// promises it never fails the caller's work, so this is where that promise is
/// kept: refused here, by name, before anything is sent.
fn an_object(payload: serde_json::Value) -> Result<serde_json::Value> {
    if payload.is_object() {
        Ok(payload)
    } else {
        Err(AppError::internal("event.payload_not_an_object").on_field("payload"))
    }
}

/// The statement that writes an event, for a module that puts it inside its own
/// transaction.
///
/// Bind `$event_name`, `$event_payload` and `$script_depth` alongside whatever
/// the write itself binds, and the event cannot be committed without the row
/// or the row without the event. `$script_depth` is [`script_depth`]: a script
/// that reached this write keeps its depth, and a person is zero.
pub fn statement() -> &'static str {
    "CREATE type::record('_outbox', rand::ulid()) SET
         name = $event_name, payload = $event_payload, at = time::now(),
         attempts = 0, delivered = [], delivered_at = NONE, last_error = NONE,
         asked_by = $event_origin, approval_chain = $event_approvals, triggered_by = $event_trigger ?? NONE, unknown_origin = $event_origin_unknown, script_depth = $script_depth"
}

/// Say that something happened.
///
/// Never fails the caller's work: an event nobody is listening for is written
/// like any other and marked delivered the first time the outbox is drained.
/// Whether anybody cares is not the business of the module that raised it.
pub async fn publish(handle: &Handle, name: &str, payload: serde_json::Value) -> Result<String> {
    let payload = an_object(payload)?;
    let id = crate::ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('_outbox', $id) SET
                 name = $name, payload = $payload, at = time::now(),
                 attempts = 0, delivered = [], delivered_at = NONE, last_error = NONE,
                 asked_by = $event_origin, approval_chain = $event_approvals, triggered_by = $event_trigger ?? NONE, unknown_origin = $event_origin_unknown, script_depth = $script_depth",
        )
        .bind(("id", id.clone()))
        .bind(("name", name.to_string()))
        .bind(("payload", payload))
        .bind(("script_depth", current_depth()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    tracing::debug!(event = name, "published");
    Ok(id)
}

/// `publish`, for a caller whose own write is already committed.
///
/// A failure here is logged and not returned. Returned, it would tell the
/// caller that a write failed which has in fact happened, and the registry,
/// seeing an error, would leave that write out of the audit chain: a row in
/// the database with no entry saying who made it (the phase-3 audit). An event
/// that must not be lost goes inside the write's own transaction instead
/// (`statement`).
pub async fn announce(handle: &Handle, name: &str, payload: serde_json::Value) {
    if let Err(err) = publish(handle, name, payload).await {
        tracing::error!(
            event = name,
            code = err.code,
            "a committed write's event was not written"
        );
    }
}

/// What the outbox still owes, oldest first — **the first `PAGE` of it**.
///
/// Not the whole of it, and the name used to suggest otherwise while
/// `set_aside` below has no limit at all, so the pair read as though both were
/// complete. It matters because a failing event keeps its `at`: five hundred of
/// them sit at the head of this window until each has burned all five attempts,
/// and everything raised behind them waits. An operator was told five hundred
/// with no way to learn there were six hundred; `depth` is that way.
pub async fn pending(handle: &Handle) -> Result<Vec<Event>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name, payload, at, attempts, delivered, delivered_at, last_error, asked_by, approval_chain, triggered_by, unknown_origin, script_depth ?? 0 AS script_depth
             FROM {OUTBOX}
             WHERE delivered_at IS NONE AND attempts < {ATTEMPTS}
                   AND (claimed_until IS NONE OR claimed_until < time::now())
             ORDER BY at ASC LIMIT {PAGE}"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Take the next page of waiting events for this runner, and only those no
/// other runner is holding.
///
/// Two steps, because SurrealDB has no `UPDATE … ORDER BY … LIMIT` — measured,
/// 3.2.4. The first picks the page in order; the second claims those ids and
/// answers with the ones it really got, so two drains asking at the same moment
/// come away with disjoint sets rather than with the same events twice.
///
/// `drain` used to claim nothing at all: it selected the waiting rows, ran the
/// handlers and only then wrote `delivered_at`. Two passes overlapping meant
/// one receipt posted to the ledger twice, and `events.drain` is a registered
/// action — so the second pass needs no second server, only an owner or an
/// agent pressing something while the scheduled one is running.
async fn claim(handle: &Handle, runner: &str) -> Result<Vec<Event>> {
    let waiting = pending(handle).await?;
    if waiting.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = waiting.into_iter().map(|event| event.id).collect();
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE $ids.map(|$id| type::record('{OUTBOX}', $id))
                 SET claimed_by = $runner, claimed_until = time::now() + {LEASE_MINUTES}m
                 WHERE claimed_until IS NONE OR claimed_until < time::now()
                 RETURN record::id(id) AS id, name, payload, at, attempts, delivered,
                        delivered_at, last_error, asked_by, approval_chain, triggered_by, unknown_origin, script_depth ?? 0 AS script_depth"
        ))
        .bind(("ids", ids))
        .bind(("runner", runner.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What one pass of the drain did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pass {
    pub delivered: usize,
    /// Events nobody was listening for. Not a failure: a module that says what
    /// happened is doing its job whether or not anybody cares yet, and the
    /// alternative — refusing to publish until somebody subscribes — would make
    /// adding a subscriber a change to the module that raises the event.
    pub unheard: usize,
    pub failed: usize,
    /// Events a subscriber is owed whose module is read-only now. No attempt is
    /// spent on them: they wait in the outbox until it is open again.
    pub held: usize,
    /// Events that have been asked for `ATTEMPTS` times and will not be asked
    /// again, counted so a pass that leaves work behind does not look clean.
    ///
    /// They are not in `pending`, so the drain never saw them and reported
    /// zero of everything — which is exactly what an empty outbox reports. A
    /// workspace whose events had all been abandoned looked, in the log, like a
    /// workspace with nothing to do.
    pub abandoned: usize,
    /// How many events are still owed after this pass — the whole outbox, not
    /// the page this pass worked through. A wall of failing events at the head
    /// of the queue holds everything behind it, and this is the only number
    /// that says how much everything is.
    pub waiting: usize,
}

/// Hand every waiting event to whoever subscribed, once.
///
/// A subscriber that fails leaves the event where it is with its attempt count
/// raised and its reason written down, so the next pass tries again and a person
/// looking at a stuck outbox can see why. After `ATTEMPTS` it is set aside
/// rather than retried for ever.
///
/// Two things this is careful about, both of them about not doing work twice:
///
/// - **Who is asked is per subscriber, not per event.** A subscriber that has
///   already succeeded is never asked again, whatever a different subscriber on
///   the same event does.
/// - **A failure stops that subscriber, not the others.** They are independent
///   by construction — nobody is waiting for any of them — so one being down is
///   not a reason for the rest not to run.
///
/// A subscriber whose module is read-only is not asked and not forgotten: the
/// event waits for it (`mark_held`), while the others have theirs. If the
/// module is switched off instead, the event ends like any other nobody in the
/// workspace listens for.
pub async fn drain(
    ctx: &Ctx,
    handle: &Handle,
    subscribers: &[SubscriberDef],
    runner: &str,
) -> Result<Pass> {
    let mut pass = Pass::default();
    for event in claim(handle, runner).await? {
        let erasure = event.name == crate::erasure::DONE;
        let restored = erasure && event.payload["restored"] == true;
        let listening: Vec<&SubscriberDef> = subscribers
            .iter()
            .filter(|def| {
                // Explicit cleanup follows stored data even after a grant ends.
                // Wildcard scripts keep their grant check and skip replay only.
                if def.event == event.name {
                    erasure || ctx.may_use(def.name)
                } else {
                    def.event == "*" && !restored && ctx.may_use(def.name)
                }
            })
            // And one that already succeeded is not asked twice.
            .filter(|def| !event.delivered.iter().any(|done| done == def.name))
            .collect();
        if listening.is_empty() {
            mark_delivered(handle, &event.id).await?;
            // Nobody was ever listening, or everybody has already had it. The
            // two are different things and the count says which.
            if event.delivered.is_empty() {
                pass.unheard += 1;
            } else {
                pass.delivered += 1;
            }
            continue;
        }
        let mut done: Vec<String> = Vec::new();
        let mut trouble: Option<AppError> = None;
        let mut held = false;
        for def in listening {
            // An erasure is the exception: it reaches what a module kept,
            // whether or not anybody may add to it.
            if !erasure && ctx.is_read_only(crate::entitlement::module_of(def.name)) {
                held = true;
                continue;
            }
            // Each subscriber runs in a task of its own, and that is about a
            // panic rather than about concurrency.
            //
            // A handler awaited bare unwinds through `drain`, through
            // `Registry::call`, through `jobs::tick` and out of the spawned
            // loop the scheduler lives in — whose `JoinHandle` is dropped, so
            // nothing notices. One `unwrap()` on a malformed payload and the
            // outbox is never drained again, no alert rule is ever evaluated
            // again, and the only sign is a line on stderr. A restart buys one
            // more pass.
            //
            // A panic in a spawned task comes back as a `JoinError` instead,
            // so it is this subscriber's failure: the attempt count rises, the
            // reason is written on the row, and after `ATTEMPTS` the event is
            // set aside like any other — which is what the constant's own
            // comment promised and what a bare `await` made untrue.
            // The subscriber's task does not inherit this one. The depth is the
            // event's, or this run's if it is already deeper: a delivery that
            // happens inside a script must not start the next event at zero.
            let carried = u32::try_from(event.script_depth)
                .unwrap_or(0)
                .max(script_depth());
            // Its own call: what a subscriber asks an approval for is not
            // what the pass that delivers the event waits for.
            let ctx_for_run = ctx
                .for_delivery(
                    event.asked_by.clone().unwrap_or_default(),
                    event.triggered_by.clone(),
                )
                .with_approval_chain(event.approval_chain.clone().unwrap_or_default())
                .with_missing_history(event.unknown_origin.unwrap_or(event.asked_by.is_none()))
                .for_action(def.name);
            let event_for_run = event.clone();
            let handler = def.handler;
            let running = tokio::spawn(async move {
                as_script_depth(carried, handler(ctx_for_run, event_for_run)).await
            });
            let outcome = match running.await {
                Ok(result) => result,
                Err(join) if join.is_panic() => {
                    Err(AppError::internal("event.subscriber_panicked"))
                }
                Err(_) => Err(AppError::internal("event.subscriber_stopped")),
            };
            match outcome {
                Ok(()) => done.push(def.name.to_string()),
                // It writes in another module, and that one is read-only.
                Err(err) if err.is_read_only() => held = true,
                Err(err) => {
                    tracing::error!(
                        subscriber = def.name,
                        event = event.name,
                        code = err.code,
                        "a subscriber failed"
                    );
                    // The first reason is the one written down, and the rest of
                    // the subscribers still run.
                    trouble.get_or_insert(err);
                }
            }
        }
        match trouble {
            None if held => {
                mark_held(handle, &event.id, &done).await?;
                pass.held += 1;
            }
            None => {
                mark_delivered(handle, &event.id).await?;
                pass.delivered += 1;
            }
            Some(err) => {
                mark_failed(handle, &event.id, &err.code, &done).await?;
                pass.failed += 1;
            }
        }
    }
    pass.abandoned = set_aside(handle).await?.len();
    // What is still owed after this pass, which is not the same as what this
    // pass saw: `pending` answers with one page.
    pass.waiting = depth(handle).await?;
    if pass.abandoned > 0 {
        tracing::warn!(
            abandoned = pass.abandoned,
            "events nobody will ask for again are waiting in this workspace's outbox"
        );
    }
    Ok(pass)
}

async fn mark_delivered(handle: &Handle, id: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('_outbox', $id)
             SET delivered_at = time::now(), claimed_by = NONE, claimed_until = NONE",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// How long a held event waits before it is looked at again. Longer than a
/// pass, so that the held ones do not fill the page every pass works through.
const HELD_MINUTES: u32 = 15;

/// The event waits for a module that is read-only: no attempt is spent,
/// because nothing went wrong, and whoever had it is not asked again.
async fn mark_held(handle: &Handle, id: &str, done: &[String]) -> Result<()> {
    handle
        .conn()
        .query(format!(
            "UPDATE type::record('_outbox', $id)
             SET last_error = $code, delivered = array::union(delivered, $done),
                 claimed_by = NONE, claimed_until = time::now() + {HELD_MINUTES}m"
        ))
        .bind(("id", id.to_string()))
        .bind(("code", crate::error::READ_ONLY))
        .bind(("done", done.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// The event stays where it is, with one more attempt against it, the reason
/// written down, and whoever *did* succeed on this pass recorded so that they
/// are not asked again.
async fn mark_failed(handle: &Handle, id: &str, code: &str, done: &[String]) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('_outbox', $id)
             SET attempts = attempts + 1, last_error = $code,
                 delivered = array::union(delivered, $done),
                 claimed_by = NONE, claimed_until = NONE",
        )
        .bind(("id", id.to_string()))
        .bind(("code", code.to_string()))
        .bind(("done", done.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Events that have been asked for too many times, for whoever is looking at
/// why something never happened.
pub async fn set_aside(handle: &Handle) -> Result<Vec<Event>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name, payload, at, attempts, delivered, delivered_at, last_error, asked_by, approval_chain, triggered_by, unknown_origin, script_depth ?? 0 AS script_depth
             FROM {OUTBOX}
             WHERE delivered_at IS NONE AND attempts >= {ATTEMPTS}
             ORDER BY at ASC"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// How many events the outbox still owes, however many that is.
///
/// `pending` answers with one page, which is right for a drain and wrong for
/// anybody asking how far behind a workspace is. Five hundred failing events
/// sit at the head of that page until each has burned its attempts, and
/// everything raised behind them waits — with nothing, before this, able to say
/// how much *everything* was.
pub async fn depth(handle: &Handle) -> Result<usize> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT count() AS waiting FROM {OUTBOX}
             WHERE delivered_at IS NONE AND attempts < {ATTEMPTS}
             GROUP ALL"
        ))
        .await
        .map_err(AppError::from)?;
    #[derive(serde::Deserialize, surrealdb::types::SurrealValue)]
    struct Waiting {
        waiting: i64,
    }
    let rows: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    Ok(rows.first().map(|row| row.waiting).unwrap_or(0).max(0) as usize)
}
