//! A write sent twice lands once (spec 032).
//!
//! A phone that lost its answer on a bad connection sends the same write
//! again: a dish ordered twice, a stock issue booked twice. A write may carry
//! an `Idempotency-Key`. The same key from the same caller within a day is
//! answered with what the first call wrote, and writes nothing.
//!
//! What is kept for a key is the key (as a digest, with the caller), the
//! action, when, and the record or approval request the first call wrote — never the request, nor
//! anything worked out from it, nor the answer: nothing a person typed stays a
//! day longer because of a key. A digest of the request would have let a key
//! sent with another request be told apart, and would also have let anybody
//! with the table and a guess at a phone number confirm the guess. So the line
//! drawn is the action: the same key for another action is refused.

use std::sync::{Arc, LazyLock};

use futures::FutureExt;
use tokio::sync::OwnedSemaphorePermit;
use tracing::Instrument;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::registry::{ActionKind, Became, Dispatched, Registry};

tokio::task_local! {
    static TURN: Arc<OwnedSemaphorePermit>;
}

/// Share the workspace turn with any keyed write the request starts.
/// The last of the request and the write to finish releases the turn.
pub async fn with_turn<T>(turn: OwnedSemaphorePermit, request: impl Future<Output = T>) -> T {
    TURN.scope(Arc::new(turn), request).await
}

// Register before spawning so shutdown also sees work whose caller went
// away before the first poll. The server bounds the whole drain.
static ACTIVE: LazyLock<tokio::sync::watch::Sender<usize>> =
    LazyLock::new(|| tokio::sync::watch::channel(0).0);

struct ActiveWrite;
impl Drop for ActiveWrite {
    fn drop(&mut self) {
        ACTIVE.send_modify(|count| *count -= 1);
    }
}

/// Called once the doors have stopped admitting requests.
pub async fn drain() {
    let mut active = ACTIVE.subscribe();
    let _ = active.wait_for(|count| *count == 0).await;
}

/// The longest key taken. A UUID is 36; room for a client's own scheme.
pub const LONGEST_KEY: usize = 200;

pub(crate) fn review_key(at: chrono::DateTime<chrono::Utc>, company: &str, nonce: &str) -> String {
    format!("review.{}.{company}.{nonce}", at.timestamp())
}

/// A card's key with what the card shows on it (`crate::review`). The card
/// itself is the key without it, so a fresh card of the same step is the same
/// write: it can be made once, whichever of the two is pressed.
pub(crate) fn showing(key: &str, shown: Option<&str>) -> String {
    let card = card_of(key);
    match shown {
        Some(shown) => format!("{card}.{shown}"),
        None => card.to_owned(),
    }
}

/// A review key without what its card shows.
pub(crate) fn card_of(key: &str) -> &str {
    key.match_indices('.')
        .nth(3)
        .map_or(key, |(at, _)| &key[..at])
}

fn shown_on(key: &str) -> Option<&str> {
    key.splitn(5, '.').nth(4)
}

// Old cards have no company. They cannot safely be upgraded at press time.
pub(crate) fn check_review(ctx: &Ctx, key: &str) -> Result<()> {
    let ended = || AppError::conflict("agents.review_ended");
    let mut parts = key.split('.');
    if parts.next() != Some("review") {
        return Err(ended());
    }
    let stamp = parts
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or_else(ended)?;
    let company = parts.next().ok_or_else(ended)?;
    if parts.next().is_none_or(str::is_empty)
        || parts.next().is_some_and(str::is_empty)
        || parts.next().is_some()
        || ctx.now().timestamp().abs_diff(stamp) >= 23 * 3600
    {
        return Err(ended());
    }
    if ctx.current_company().as_deref() != Some(company) {
        return Err(AppError::forbidden("agents.review_company"));
    }
    Ok(())
}

/// `registry.call`, but a write that carries a key runs once per caller and
/// key in a day; a repeat is answered `{ "id": <what the first wrote>,
/// "repeated": true }`. A read, or a write with no key, is simply called.
///
/// From inside a handler, a write that waits for an approval makes the
/// handler's own call wait for it, as with [`Registry::call`]; so does a repeat
/// of one, until it is approved and written.
///
/// A key is taken before the write and given back if the write is refused, so
/// a refused write may be sent again with the same key. One sent again
/// while the first is still running is told so (`once.in_flight`).
pub async fn call(
    registry: &Registry,
    ctx: &Ctx,
    name: &str,
    input: serde_json::Value,
    key: Option<&str>,
) -> Result<serde_json::Value> {
    dispatch(registry, ctx, name, input, key)
        .await
        .map(|did| did.handed_on(ctx))
}

/// [`call`], as [`Registry::dispatch`] is to [`Registry::call`]: it says whether
/// the write was made or waits for an approval, and its caller decides. A
/// repeat of one that asked says so too, with where its request stands in the
/// answer.
pub async fn dispatch(
    registry: &Registry,
    ctx: &Ctx,
    name: &str,
    input: serde_json::Value,
    key: Option<&str>,
) -> Result<Dispatched> {
    let Some(key) = key else {
        return registry.dispatch(ctx, name, input).await;
    };
    if registry.get(name)?.kind != ActionKind::Write {
        return registry.dispatch(ctx, name, input).await;
    }
    // Before the retry key is written. A write during an update is refused
    // with nothing recorded (ADR 0049).
    if ctx.files().maintenance() {
        return Err(AppError::busy("updating"));
    }
    if key.is_empty() || key.len() > LONGEST_KEY || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(AppError::new("once.bad_key").with("most", LONGEST_KEY));
    }
    // A stale review must never outlive its retry claim. Ordinary caller
    // keys retain the rolling one-day policy.
    let mut card = key;
    let mut shown = None;
    if ctx.principal().kind == "person" && key.starts_with("review.") {
        check_review(ctx, key)?;
        card = card_of(key);
        shown = shown_on(key).map(str::to_owned);
        // A card that could not show what its module works out has no press.
        if registry.review_of(name).is_some() && shown.is_none() {
            return Err(AppError::conflict("agents.review_ended"));
        }
    }
    // Authorised first, so a key is never taken for a call that would be
    // refused at the door.
    registry.authorize(ctx, name)?;
    let id = crate::identity::digest_of(&format!("{}\0{card}", ctx.actor()));

    // Claim inside the task too: the database can commit a claim before
    // its future delivers the result. Dropping a JoinHandle detaches it.
    let registry = registry.clone();
    let ctx = ctx.clone();
    let name = name.to_owned();
    ACTIVE.send_modify(|count| *count += 1);
    let active = ActiveWrite;
    // Spawned tasks do not inherit task locals. A single-workspace server
    // and callers outside the door have no turn to carry.
    let turn = TURN.try_with(Arc::clone).ok();
    // The request stops waiting when its database is lost
    // (`Db::while_connected`). The write does not stop with it: it ends when
    // the driver answers it, and its key says what became of it.
    crate::db::writing();
    tokio::spawn(
        async move {
            let _active = active;
            let _turn = turn;
            let write = keyed(&registry, &ctx, &name, input, id);
            match shown {
                Some(shown) => crate::review::pressed(&name, &shown, write).await,
                None => write.await,
            }
        }
        .in_current_span(),
    )
    .await
    .map_err(|_| AppError::internal("shell.failed"))?
}

/// A request and its decision survive the process that accepted the press.
/// Module effects commit with the decision. An action policy runs afterwards,
/// so an approved request without its execution result is still pending.
pub(crate) use crate::approval::Standing as Receipt;

async fn decision(ctx: &Ctx, requests: &str) -> Result<Receipt> {
    let standing = crate::approval::standings(ctx.handle(), &[requests.to_owned()])
        .await?
        .pop()
        .flatten();
    // One in a company this person is not in, or no longer: it says no more to
    // them than that it is asked for.
    Ok(standing.unwrap_or(Receipt::Waiting))
}

fn status(receipt: Receipt) -> serde_json::Value {
    match receipt {
        Receipt::Waiting => serde_json::json!({"waiting":true}),
        Receipt::Refused => serde_json::json!({"refused":true}),
        Receipt::Unknown => serde_json::json!({"unknown":true}),
        Receipt::Done(id) => serde_json::json!({"approved":true,"id":id}),
    }
}

/// `asked`: whether an approval request stands behind it.
fn became(receipt: &Receipt, asked: bool) -> Became {
    match receipt {
        Receipt::Waiting => Became::Waiting,
        Receipt::Refused => Became::Refused,
        Receipt::Unknown => Became::Unknown,
        Receipt::Done(_) if asked => Became::Approved,
        Receipt::Done(_) => Became::Done,
    }
}

/// Read a pressed card without ever dispatching the original write. What
/// became of that write is the outcome here too, beside the answer.
pub async fn review_status(
    registry: &Registry,
    ctx: &Ctx,
    input: serde_json::Value,
) -> Result<Dispatched> {
    #[derive(serde::Deserialize)]
    struct Check {
        key: String,
        action: String,
    }
    let check: Check = crate::wire::read(input)?;
    registry.authorize(ctx, &check.action)?;
    let (receipt, approval) = read_receipt(ctx, &check.key, &check.action).await?;
    Ok(Dispatched {
        became: became(&receipt, approval.is_some()),
        answer: status(receipt),
        approval,
        repeat: false,
    })
}

pub(crate) async fn receipt(ctx: &Ctx, key: &str, action: &str) -> Result<Receipt> {
    Ok(read_receipt(ctx, key, action).await?.0)
}

/// What became of a pressed card's write, and the request it asked with.
async fn read_receipt(ctx: &Ctx, key: &str, action: &str) -> Result<(Receipt, Option<String>)> {
    check_review(ctx, key)?;
    let id = crate::identity::digest_of(&format!("{}\0{}", ctx.actor(), card_of(key)));
    let mut result = ctx
        .handle()
        .conn()
        .query(
            "SELECT written, approval FROM retry_key WHERE id = type::record('retry_key', $id)
         AND action = $action AND (done = true OR approval != NONE) AND at >= time::now() - 1d",
        )
        .bind(("id", id))
        .bind(("action", action.to_owned()))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = result.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::conflict("once.in_flight"))?;
    if let Some(request) = row["approval"].as_str() {
        return Ok((decision(ctx, request).await?, Some(request.to_owned())));
    }
    let written = row["written"].as_str().map(str::to_owned);
    Ok((Receipt::Done(written), None))
}

async fn keyed(
    registry: &Registry,
    ctx: &Ctx,
    name: &str,
    input: serde_json::Value,
    id: String,
) -> Result<Dispatched> {
    // A key older than a day is no key: it is not cleared here, where two
    // keyed writes at once would collide on the clearing (Yerly, 2026-10-06),
    // but ignored and written over; the door's sweeper clears it.
    crate::door::counted_in(ctx.handle());
    let mut taken = ctx
        .handle()
        .guarded(
            "LET $was = type::record('retry_key', $id).{ action, done, written, approval, decision, at };
             LET $found = IF $was.at != NONE AND $was.at >= time::now() - 1d THEN $was ELSE NONE END;
             IF $found = NONE {
                 UPSERT type::record('retry_key', $id)
                     SET action = $action, at = time::now(), done = false, written = NONE, approval = NONE, decision = NONE
             };
             RETURN $found",
        )
        .bind("id", &id)
        .bind("action", name)
        .run()
        .await?;
    let found: Option<serde_json::Value> = taken.answer()?;
    if let Some(found) = found.filter(|found| !found["action"].is_null()) {
        if found["action"].as_str() != Some(name) {
            return Err(AppError::conflict("once.other_action").with("action", name));
        }
        if let Some(request) = found["approval"].as_str() {
            let receipt = decision(ctx, request).await?;
            let became = became(&receipt, true);
            let mut answer = status(receipt);
            answer["request"] = request.into();
            answer["repeated"] = true.into();
            return Ok(Dispatched {
                answer,
                approval: Some(request.into()),
                became,
                repeat: true,
            });
        }
        if found["done"].as_bool() != Some(true) {
            return Err(AppError::conflict("once.in_flight"));
        }
        // A second press by the approver repeats the decision's own
        // answer, only while they can still see its request.
        let mut answer = serde_json::json!({ "id": found["written"] });
        if let Some(request) = found["decision"]["request"].as_str()
            && crate::approval::standings(ctx.handle(), &[request.to_owned()])
                .await?
                .pop()
                .flatten()
                .is_some()
        {
            answer = found["decision"].clone();
        }
        answer["repeated"] = true.into();
        return Ok(Dispatched {
            repeat: true,
            ..Dispatched::done(answer)
        });
    }

    let result = std::panic::AssertUnwindSafe(registry.dispatch(ctx, name, input))
        .catch_unwind()
        .await
        .map_err(|_| {
            // The action may already have committed. Leave the claim held
            // and bypass the ordinary refusal path below.
            tracing::error!(action = name, "keyed write panicked");
            AppError::internal("shell.failed")
        })?;
    match result {
        Ok(did) => {
            let written = did
                .answer
                .get("id")
                .and_then(|id| id.as_str())
                .map(str::to_string);
            let kept = ctx
                .handle()
                .guarded(
                    // `?? NONE`: an answer that names no record binds as
                    // null, which the field refuses, and the key was then
                    // left "running" and its repeat answered `once.in_flight`
                    // for a day (found by spec 036's console reply test).
                    "UPDATE type::record('retry_key', $id)
                     SET done = $done, written = $written ?? NONE, approval = $approval ?? NONE,
                         decision = $decision ?? NONE",
                )
                .bind("id", &id)
                .bind("done", did.approval.is_none())
                .bind("approval", did.approval.as_deref())
                .bind("written", written)
                .bind(
                    "decision",
                    (name == "approvals.decide").then_some(&did.answer),
                )
                .run()
                .await;
            if let Err(err) = kept {
                // The write happened; a key that still says "running" answers
                // its repeat `once.in_flight` for a day rather than writing
                // twice, which is the side to be wrong on.
                tracing::error!(code = %err.code, action = name, "a retry key was not marked done");
            }
            Ok(did)
        }
        // Keep the claim when the write may have committed.
        Err(err) if err.code == "db.outcome_unknown" => Err(err),
        Err(refused) => {
            let given_back = ctx
                .handle()
                .guarded("DELETE type::record('retry_key', $id)")
                .bind("id", &id)
                .run()
                .await;
            if let Err(err) = given_back {
                tracing::error!(code = %err.code, action = name, "a retry key was not given back");
            }
            Err(refused)
        }
    }
}
