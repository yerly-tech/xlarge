use super::*;

/// A transaction that has not run yet.
#[must_use = "a guarded transaction does nothing until it is run"]
pub struct Guarded<'a> {
    pub(super) handle: &'a Handle,
    pub(super) body: String,
    pub(super) binds: Vec<(String, serde_json::Value)>,
    pub(super) attempts: u32,
}

/// How long a contended write keeps trying, from its first attempt (spec 141).
///
/// A count measured nothing a person waits for: twelve attempts were about a
/// second and a half, and four hundred people issuing from one lot over two
/// servers, sixteen at a time each, answered 352 of them `db.conflict`
/// (`never-negative`, ISSUES=400, measured on 3.3.4). It starts once the
/// request has its workspace's turn, which it may have waited up to ten
/// seconds for (`door::workspaces::WAIT`). Each attempt is a transaction of its
/// own, and nothing is held between two: no transaction, no lock.
///
/// Only `worth_another_try` reads it, beside `LEAST_TRIES`.
const RETRY_FOR: std::time::Duration = std::time::Duration::from_secs(3);

/// How many times a contended write is tried at least, however long one of the
/// tries takes.
///
/// `RETRY_FOR` alone gave a write one try when its first took longer than
/// that on a busy machine: it collided once and was answered `db.busy`. When
/// every attempt is slower than the pause, one writer of a crowd lands each
/// round, so a crowd needs about as many tries as it has people. Measured with
/// `just rehearse slow-tries` (4.1.4 on surrealkv, attempts held 400 ms, ten
/// rounds a size): five tries landed all of three at once and 39 of 40 with
/// four at once; six landed every write of two, three, four and six at once.
/// Eight at once needed eight and sixteen needed seventeen; a crowd that size
/// is told it is busy once `RETRY_FOR` is over too.
///
/// A person does not wait without end for it. The tries are counted, a request
/// is cut off at thirty seconds by the door (`xlarge_door::Limits::timeout`)
/// and a read action by `READ_DEADLINE`, whatever try it is on. A write action
/// has no deadline of its own, for the reason `READ_DEADLINE` gives.
pub(super) const LEAST_TRIES: u32 = 6;

/// Whether a write that collided on its `attempt`th try, the first of them at
/// `started`, is tried again: every retry of a person's write asks here.
pub(crate) fn worth_another_try(attempt: u32, started: std::time::Instant) -> bool {
    worth_another_try_for(RETRY_FOR, attempt, started)
}

fn worth_another_try_for(wait: Duration, attempt: u32, started: std::time::Instant) -> bool {
    attempt < LEAST_TRIES || started.elapsed() < wait
}

/// How long a schema waits for the apply another process is making (spec 006).
///
/// A schema file is not a person's write and nobody is holding a request open
/// for it: a boot, or a workspace opening, may wait. Five minutes is past the
/// longest boot measured for a large workspace (spec 138: 52.7 s over 100,000
/// ledger entries), and it is still a bound — a catalogue that stays broken
/// answers `db.busy` rather than waiting for ever.
pub(crate) const SCHEMA_RETRY_FOR: std::time::Duration = std::time::Duration::from_secs(300);

/// A collision that outlasted `RETRY_FOR` and `LEAST_TRIES` is told as what it is to a person:
/// busy, try again in a moment. `db.conflict` never reaches anybody; a record
/// another person changed since it was read is each module's `.stale`.
pub fn spent(err: AppError) -> AppError {
    if err.code == "db.conflict" {
        AppError::busy("db.busy")
    } else {
        err
    }
}

/// How long a read may run before it is cut off.
///
/// SurrealDB has no server-wide query timeout (issue #7192), so one expensive
/// read — an alert rule somebody wrote badly, a list over a table nobody
/// indexed — can hold a thread for ever, and on a server shared by many
/// workspaces the others pay for it. A read carries this twice: as a `TIMEOUT`
/// on the statements the platform writes for it (lists and alert rules), which
/// the database enforces itself, and as the deadline the registry puts around
/// every read action (`Registry::call`). Measured on 3.2.4: a statement that
/// took 2.6 s untimed was cut at 202 ms by `TIMEOUT 200ms`, and the engine
/// answered the next query at once.
///
/// Writes carry none. A write abandoned by the caller can still commit, and
/// then it has happened with no entry in the audit chain, which is worse than
/// a slow answer. A write here is one guarded transaction over the rows it
/// names.
pub const READ_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a test waits for work it is not timing: a read in a walk, an event
/// that has to arrive. A wait ends when the work does, so this costs a green
/// test nothing, and a busy machine (the gate has run at a load of 70) does not
/// reach it. No server runs to it.
pub const TEST_BUDGET: std::time::Duration = std::time::Duration::from_secs(300);

/// `READ_DEADLINE` as SurrealQL writes a duration.
pub fn read_timeout_clause() -> String {
    format!("TIMEOUT {}s", READ_DEADLINE.as_secs())
}

/// `USE` a namespace and database, again when it collides. `USE` writes to the
/// catalogue the first time a database is named, and two processes opening
/// the same new one collide on it: one of two `tenant::create` at once was
/// answered `db.conflict` there (`just rehearse outbox`, measured on 3.3.4,
/// spec 141).
pub(super) async fn use_database(
    conn: &Surreal<Any>,
    namespace: &str,
    database: &str,
) -> Result<()> {
    again_on_conflict(|| async move {
        conn.use_ns(namespace)
            .use_db(database)
            .await
            .map(|_| ())
            .map_err(AppError::from)
    })
    .await
}

/// Send a definition, and send it again when another process was defining at
/// the same moment.
///
/// Two processes bring one workspace up together more often than it sounds: a
/// server and its backup booting at once, a server waiting for its workspace
/// while the command that makes it runs. SurrealDB 3.3.0 answers the second
/// writer on its catalogue with a conflict, and one of the two exited on it:
/// five of six `admin tenant create` started together against one server
/// (measured on surrealdb 3.3.0; Yerly saw it four boots of four). Only for a
/// statement that is `OVERWRITE` or `IF NOT EXISTS`, so that sending it again
/// is the same as sending it once.
pub(crate) async fn define_again_on_conflict(conn: &Surreal<Any>, text: &str) -> Result<()> {
    define_again_on_conflict_for(conn, text, RETRY_FOR).await
}

/// Run `run` again while it collides, for `RETRY_FOR` from its first try and
/// `LEAST_TRIES` times at least; a collision still there is `db.busy` (`spent`). Only for something that is
/// the same sent twice as sent once: a definition, an `UPSERT` of the same
/// content, a `USE`, live queries a failed opening ended. A transaction of
/// several statements is `Handle::guarded`'s.
pub(crate) async fn again_on_conflict<T, F, Fut>(run: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    again_on_conflict_for(RETRY_FOR, run).await
}

/// `again_on_conflict`, waiting for `wait` instead of `RETRY_FOR`. A schema
/// uses this: applying a file is the same sent twice as sent once, and a
/// caller waiting for the schema to be current may wait for the boot beside it
/// to finish.
pub(crate) async fn again_on_conflict_for<T, F, Fut>(wait: Duration, mut run: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let started = std::time::Instant::now();
    let mut attempt = 0;
    loop {
        attempt += 1;
        match run().await {
            Err(err)
                if err.code == "db.conflict" && worth_another_try_for(wait, attempt, started) =>
            {
                tracing::debug!(attempt, "two writers collided; trying again");
                tokio::time::sleep(pause_before(attempt)).await;
            }
            other => return other.map_err(spent),
        }
    }
}

/// A little longer each time, and **not the same for everybody**.
///
/// The jitter is the part that matters and the part that was missing. A fixed
/// `2 * attempt` puts every writer that collided once back on the same beat, so
/// they collide again, and again: the backoff spreads the retries out in time
/// without spreading them apart from each other. `audit::append` had this
/// written down — "so that writers who collided once do not collide again on
/// the same beat" — and the transaction runner underneath it did not use it.
/// One function now, so the next place that retries cannot get it wrong
/// separately.
///
/// **Doubling, and spread across half of each step.** It grew by 3 ms a time,
/// which let twelve attempts wait a quarter of a second in all, and 6 ms of
/// jitter. SurrealDB 3.2's memory engine lost an update now and then instead
/// of reporting a collision; 3.3.0's reports every one, and two hundred people
/// issuing from one lot over two servers then ran out of attempts 159 times
/// (`scripts/rehearse/never-negative.sh`, measured on 3.3.0). The ceiling
/// doubles from 3 ms to 200 ms, and each writer waits somewhere in its upper
/// half, so a crowd on one row thins out over a second or two.
pub(crate) fn pause_before(attempt: u32) -> std::time::Duration {
    let ceiling = (3u64 << attempt.saturating_sub(1).min(7)).min(200);
    let spread = ceiling / 2 + 1;
    let jitter = u64::from(chrono::Utc::now().timestamp_subsec_nanos()) % spread;
    std::time::Duration::from_millis(ceiling - ceiling / 2 + jitter)
}

impl Guarded<'_> {
    /// A value for the body. Binding covers every statement in it, so no
    /// caller's text ever reaches the SQL — which is what keeps one tenant's
    /// database out of another's reach, since `USE DB` inside a query body
    /// would otherwise be a way across.
    pub fn bind(mut self, key: impl Into<String>, value: impl serde::Serialize) -> Self {
        let value = serde_json::to_value(value).unwrap_or(serde_json::Value::Null);
        self.binds.push((key.into(), value));
        self
    }

    /// Add another module's statements to this transaction. The module keeps
    /// ownership of its SQL; the caller chooses the order and runs it once.
    pub fn and(mut self, body: impl Into<String>) -> Self {
        self.body.push_str(";\n");
        self.body.push_str(body.into().trim());
        self
    }

    /// Run the body as a single statement with one answer. On 4.1 a RETURN
    /// inside an IF exits its statement, so a plain batch would also execute
    /// all writes following the early return.
    pub async fn run_block(mut self) -> Result<Committed> {
        self.body = format!("RETURN {{\n{}\n}}", self.body);
        self.run().await
    }

    /// How many times to run the body again when two writers collide. A
    /// conflicted transaction committed nothing, so running it again is safe —
    /// unless the body draws from a `DEFINE SEQUENCE`, which is not rolled
    /// back. `series` uses a counter row for exactly that reason.
    pub fn attempts(mut self, attempts: u32) -> Self {
        self.attempts = attempts.max(1);
        self
    }
}

/// The error that says what went wrong, out of the several a failed
/// transaction reports.
///
/// Every statement of an aborted transaction carries a placeholder; exactly one
/// carries the cause. Picking the lowest-numbered error picks a placeholder, so
/// the cause is looked for by what it is not.
///
/// A placeholder is the whole message and nothing else. A cause may quote one:
/// a THROW that names an earlier failure in its params is still the cause, and
/// looking for the phrase inside the message dropped it as filler.
pub(crate) fn first_real_error(
    errors: std::collections::HashMap<usize, surrealdb::Error>,
) -> AppError {
    let mut ordered: Vec<(usize, surrealdb::Error)> = errors.into_iter().collect();
    ordered.sort_by_key(|(at, _)| *at);
    let cause = ordered.iter().find(|(_, err)| !is_placeholder(err));
    match cause {
        Some((at, err)) => crate::error::from_database_error_at(err, Some(*at)),
        // Every error was a placeholder, which should not happen; say so rather
        // than inventing a code.
        None => AppError::internal("db.transaction_failed_without_a_cause"),
    }
}

/// The two messages SurrealDB 4.1.2 puts on the statements of a transaction
/// that failed elsewhere (`finalise_slots` in its `dbs/executor.rs`): every
/// statement before the failure, and the `COMMIT`.
const PLACEHOLDERS: [&str; 2] = [
    "The query was not executed due to a failed transaction",
    "Cannot COMMIT: the transaction was aborted due to a prior error",
];

fn is_placeholder(err: &surrealdb::Error) -> bool {
    PLACEHOLDERS.contains(&err.message())
}

/// A body may not open or close a transaction of its own: the platform's
/// `BEGIN` is already around it, and a second one is an error the driver
/// reports against a statement the caller never wrote.
///
/// And it may not say `USE`. That one is not about transactions: a connection
/// is pooled and shared by every request for its workspace, and a `USE` moves
/// **the session**, not one batch — measured over ws on surrealdb 3.2.4, where
/// `session::db()` still answered the other database two queries later. A
/// workspace's own user reaches nothing over there (ADR 0023), so the damage
/// is not a leak but a silence: every later request on that connection reads
/// nothing and writes nothing, and says it went fine. Refused here because
/// this is the one door that takes a body of several statements.
pub(super) fn refuse_own_transaction(code: &str) -> Result<()> {
    for word in ["BEGIN", "COMMIT", "CANCEL"] {
        if code
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|token| token.eq_ignore_ascii_case(word))
        {
            return Err(AppError::internal("db.body_opens_a_transaction").with("statement", word));
        }
    }
    if code
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|token| token.eq_ignore_ascii_case("USE"))
    {
        return Err(AppError::internal("db.body_changes_database").with("statement", "USE"));
    }
    Ok(())
}

/// A body sent with `run` may not end early with a `RETURN` inside an `IF` or
/// a `FOR` when more statements follow it.
///
/// On SurrealDB 4 such a `RETURN` ends only the statement it is in: the
/// statements after it still run and commit, so a body that answers "already"
/// writes again. `run_block` sends the body as one block, which the `RETURN`
/// does end. A `RETURN` in the body's last statement ends nothing that follows,
/// and an `UPDATE`'s own `RETURN` clause is not a statement of its own, so
/// neither is refused. `code` has its literals and comments blanked.
pub(super) fn refuse_early_return(code: &str) -> Result<()> {
    let bytes = code.as_bytes();
    // Top-level statements, each with whether it holds an early RETURN.
    let mut statements: Vec<(bool, bool)> = Vec::new(); // (is IF or FOR, early RETURN)
    let mut openers: Vec<u8> = Vec::new();
    let mut start = 0usize;
    let mut early = false;
    let mut last_code: Option<u8> = None;
    let mut i = 0usize;
    let first_word = |from: usize, to: usize| -> String {
        code[from..to]
            .trim_start()
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase()
    };
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'{' | b'(' | b'[' => openers.push(c),
            b'}' | b')' | b']' => {
                openers.pop();
            }
            b';' if openers.is_empty() => {
                let word = first_word(start, i);
                if !code[start..i].trim().is_empty() {
                    statements.push((word == "IF" || word == "FOR", early));
                }
                start = i + 1;
                early = false;
            }
            _ => {}
        }
        let word_start = (c.is_ascii_alphabetic())
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'));
        if word_start
            && openers.last() == Some(&b'{')
            && matches!(last_code, Some(b'{') | Some(b';'))
            && code[i..].len() >= 6
            && code[i..i + 6].eq_ignore_ascii_case("RETURN")
            && code[i + 6..]
                .chars()
                .next()
                .is_none_or(|n| !n.is_ascii_alphanumeric() && n != '_')
        {
            early = true;
        }
        if !c.is_ascii_whitespace() {
            last_code = Some(c);
        }
        i += 1;
    }
    if !code[start..].trim().is_empty() {
        let word = first_word(start, code.len());
        statements.push((word == "IF" || word == "FOR", early));
    }
    let count = statements.len();
    let early_and_more = statements
        .iter()
        .enumerate()
        .any(|(at, (block, early))| *block && *early && at + 1 < count);
    if early_and_more {
        return Err(AppError::internal("db.early_return_needs_a_block"));
    }
    Ok(())
}

/// What a committed transaction returned, indexed by the body's own statements.
///
/// The driver counts `BEGIN` as statement 0, so every index a caller would
/// write by hand is off by one. That correction lives here rather than in every
/// module that ever writes a transaction.
pub struct Committed {
    pub(super) results: surrealdb::IndexedResults,
    pub(super) statements: usize,
}

impl Committed {
    /// The rows of one statement of the body, counting the body's own
    /// statements from 0.
    pub fn take<T>(&mut self, statement: usize) -> Result<T>
    where
        T: surrealdb::types::SurrealValue,
        usize: surrealdb::opt::QueryResult<T>,
    {
        self.results
            .take::<T>(statement + 1)
            .map_err(AppError::from)
    }

    /// What the body's last statement answered — normally its `RETURN`.
    pub fn answer<T>(&mut self) -> Result<T>
    where
        T: surrealdb::types::SurrealValue,
        usize: surrealdb::opt::QueryResult<T>,
    {
        // BEGIN, the body, COMMIT.
        let last = self.statements.saturating_sub(2);
        self.results.take::<T>(last).map_err(AppError::from)
    }
}

#[cfg(feature = "test-support")]
tokio::task_local! {
    static CONFLICT: (&'static str, std::cell::Cell<Option<(Db, crate::clock::Clock)>>);
}

/// Fail the first matching guarded attempt in this task and move the shared clock.
#[cfg(feature = "test-support")]
pub async fn conflict_once<T>(
    db: &Db,
    body_contains: &'static str,
    at: crate::clock::Clock,
    write: impl Future<Output = T>,
) -> T {
    let change = std::cell::Cell::new(Some((db.clone(), at)));
    CONFLICT.scope((body_contains, change), write).await
}

#[cfg(feature = "test-support")]
pub(super) fn inject_conflict(body: &str) -> Result<()> {
    CONFLICT
        .try_with(|(needle, change)| {
            if body.contains(needle)
                && let Some((db, at)) = change.take()
            {
                db.set_clock(at);
                return Err(AppError::new("db.conflict"));
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

/// Which guarded write is interrupted once it has committed, asked with the
/// body of each in turn, and what is told when the program stops there.
#[cfg(feature = "test-support")]
struct Interrupted {
    here: Box<dyn Fn(&str) -> bool + Send + Sync>,
    stop: Option<std::sync::Arc<tokio::sync::Notify>>,
}

#[cfg(feature = "test-support")]
tokio::task_local! {
    static INTERRUPTED: Interrupted;
}

/// Do `work`, and lose the reply of each guarded write of this task that
/// `here` picks: it has committed, and its caller is told that nobody knows.
#[cfg(feature = "test-support")]
pub async fn reply_lost<T>(
    here: impl Fn(&str) -> bool + Send + Sync + 'static,
    work: impl Future<Output = T>,
) -> T {
    let here = Box::new(here);
    INTERRUPTED
        .scope(Interrupted { here, stop: None }, work)
        .await
}

/// Do `work` until the first guarded write `here` picks has committed, and drop
/// it there, as a program that stops does: nothing after that write runs. None
/// when it was dropped.
#[cfg(feature = "test-support")]
pub async fn stopped_after<T>(
    here: impl Fn(&str) -> bool + Send + Sync + 'static,
    work: impl Future<Output = T>,
) -> Option<T> {
    interrupted(here, |stopped| async move {
        tokio::select! {
            biased;
            () = stopped.notified() => None,
            done = work => Some(done),
        }
    })
    .await
}

/// Do a request's work as the door does (`Db::while_connected`), and lose the
/// database once the first guarded write `here` picks has committed.
#[cfg(feature = "test-support")]
pub async fn lost_after<T>(
    here: impl Fn(&str) -> bool + Send + Sync + 'static,
    work: impl Future<Output = T>,
) -> Result<T> {
    interrupted(here, |stopped| async move {
        line::unless_lost(work, stopped.notified()).await
    })
    .await
}

#[cfg(feature = "test-support")]
async fn interrupted<T, F: Future<Output = T>>(
    here: impl Fn(&str) -> bool + Send + Sync + 'static,
    work: impl FnOnce(std::sync::Arc<tokio::sync::Notify>) -> F,
) -> T {
    let stopped = std::sync::Arc::new(tokio::sync::Notify::new());
    let interrupted = Interrupted {
        here: Box::new(here),
        stop: Some(stopped.clone()),
    };
    INTERRUPTED.scope(interrupted, work(stopped)).await
}

#[cfg(feature = "test-support")]
pub(super) async fn interrupt(body: &str) -> Result<()> {
    let stop = INTERRUPTED.try_with(|on| (on.here)(body).then(|| on.stop.clone()));
    match stop {
        Ok(Some(Some(stop))) => {
            stop.notify_one();
            std::future::pending().await
        }
        Ok(Some(None)) => Err(AppError::busy("db.outcome_unknown")),
        _ => Ok(()),
    }
}
