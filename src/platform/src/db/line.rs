//! Whether a pooled WebSocket connection still answers, and what becomes of
//! work whose database is lost.
//!
//! A slow database is not a lost one. A large import, a backup or a schema
//! step can keep every answer waiting for seconds, and work cut then was going
//! well. So nothing here is decided by one late answer. A database is lost
//! when it refuses a new connection, or when it has said nothing at all for
//! [`SILENT_FOR`]: a frozen one accepts connections and answers none.

use super::*;
use std::cell::Cell;

/// A connection that answered this recently is handed out without being asked.
/// Asking each time cost every request one more round trip for each checkout.
///
/// Short on purpose. A statement sent on a connection that has just broken
/// waits inside the driver until the database is back.
const FRESH_FOR: Duration = Duration::from_secs(2);

/// When a question has waited this long, somebody looks whether the server
/// still takes connections. Only a refusal says anything.
const KNOCK_AFTER: Duration = Duration::from_secs(1);

/// How long a database may say nothing before it is taken for lost. One that
/// is only busy, and answers nothing at all for as long as this, is taken for
/// lost too: from here the two look the same, and a person has waited enough.
pub(super) const SILENT_FOR: Duration = Duration::from_secs(10);

/// How often work in progress looks whether its database is still there.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// When one connection last answered.
pub(super) struct Heard {
    at: std::sync::Mutex<Instant>,
    /// One asks; whoever comes meanwhile takes its answer.
    asking: Mutex<Option<Answer>>,
}

impl Heard {
    /// A connection that has just been opened has just answered.
    pub(super) fn now() -> Arc<Self> {
        Arc::new(Self {
            at: std::sync::Mutex::new(Instant::now()),
            asking: Mutex::new(None),
        })
    }

    fn is_fresh(&self) -> bool {
        live_lock(&self.at).elapsed() < FRESH_FOR
    }
}

/// What asking a connection showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    /// It answers, however slowly.
    Heard,
    /// It answered with a failure of its own: the session has ended, or the
    /// connection has. A new one may be fine.
    Broken,
    /// It is silent, and the server takes no new connection.
    Refused,
    /// Nothing at all for `SILENT_FOR`.
    Silent,
}

/// Wait for `answer`. While it is late, `knock` tries a new connection and
/// says whether one was refused.
async fn listen<K, F>(
    (knock_after, silent_for): (Duration, Duration),
    answer: impl Future<Output = bool>,
    mut knock: K,
) -> Answer
where
    K: FnMut() -> F,
    F: Future<Output = bool>,
{
    let refused = async {
        loop {
            tokio::time::sleep(knock_after).await;
            if knock().await {
                return;
            }
        }
    };
    let said = async {
        tokio::select! {
            biased;
            good = answer => if good { Answer::Heard } else { Answer::Broken },
            () = refused => Answer::Refused,
        }
    };
    tokio::time::timeout(silent_for, said)
        .await
        .unwrap_or(Answer::Silent)
}

fn is_websocket(endpoint: &str) -> bool {
    endpoint.starts_with("ws://") || endpoint.starts_with("wss://")
}

/// One step of opening a connection, which is over when a server has said
/// nothing for `SILENT_FOR`. Each step has its own wait, so that a slow
/// server is given the time to open one.
pub(super) async fn in_time<T>(endpoint: &str, step: impl Future<Output = Result<T>>) -> Result<T> {
    if !is_websocket(endpoint) {
        return step.await;
    }
    tokio::time::timeout(SILENT_FOR, step)
        .await
        .map_err(|_| AppError::busy("db.unreachable"))?
}

impl Db {
    pub(super) fn is_websocket(&self) -> bool {
        is_websocket(&self.endpoint)
    }

    /// Whether a pooled connection may be handed out. Asks it only when it
    /// has not answered for a while, and never sends the caller's own work.
    pub(super) async fn ask(&self, (conn, _, heard): &Pooled) -> Answer {
        if heard.is_fresh() {
            return Answer::Heard;
        }
        let mut given_up = heard.asking.lock().await;
        if heard.is_fresh() {
            return Answer::Heard;
        }
        if let Some(answer) = *given_up {
            return answer;
        }
        let answer = listen(
            (KNOCK_AFTER, SILENT_FOR),
            async {
                let said = conn.query("RETURN true").await;
                said.and_then(|said| said.check()).is_ok()
            },
            || async {
                surrealdb::engine::any::connect(&self.endpoint)
                    .await
                    .is_err()
            },
        )
        .await;
        if answer == Answer::Heard {
            *live_lock(&heard.at) = Instant::now();
        } else {
            *given_up = Some(answer);
        }
        answer
    }

    /// Returns when the database is lost, which a slow one never is.
    async fn lost(&self) {
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            if let Err(err) = self.platform().await
                && err.code == "db.unreachable"
            {
                return;
            }
        }
    }

    /// Do a request's work, and answer for it when its database is lost
    /// meanwhile: the driver holds an unanswered statement until the database
    /// is back, which may be the whole outage.
    ///
    /// The door calls this once, around an action (`xlarge_door::lost`). What
    /// happens to the work then:
    ///
    /// - a read is dropped, and answered `db.unreachable`;
    /// - a write is dropped, and answered `db.outcome_unknown`: a statement
    ///   already sent may have been saved. One still waiting in the driver is
    ///   never sent, because its session goes with the last handle on it;
    /// - a write with a retry key is answered the same, and goes on in its own
    ///   task (`once::dispatch`): the same key sent again never writes twice;
    /// - work that said [`goes_on`] is waited for.
    pub async fn while_connected<T>(&self, work: impl Future<Output = T>) -> Result<T> {
        if !self.is_websocket() {
            return Ok(work.await);
        }
        unless_lost(work, self.lost()).await
    }
}

/// What a request is doing, for the answer when its database is lost.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    Reading,
    Writing,
    GoesOn,
}

tokio::task_local! {
    static DOING: Cell<Doing>;
}

pub(super) async fn unless_lost<T>(
    work: impl Future<Output = T>,
    lost: impl Future<Output = ()>,
) -> Result<T> {
    DOING
        .scope(Cell::new(Doing::Reading), async {
            // On the heap: a request's future is large.
            let mut work = Box::pin(work);
            tokio::select! {
                biased;
                done = &mut work => return Ok(done),
                () = lost => {}
            }
            match DOING.with(Cell::get) {
                Doing::Reading => Err(AppError::busy("db.unreachable")),
                Doing::Writing => Err(AppError::busy("db.outcome_unknown")),
                Doing::GoesOn => Ok(work.await),
            }
        })
        .await
}

/// From here on this request may have saved something.
pub(crate) fn writing() {
    DOING
        .try_with(|doing| {
            if doing.get() == Doing::Reading {
                doing.set(Doing::Writing);
            }
        })
        .ok();
}

/// This request is not dropped when its database is lost: a turn of the
/// assistant waits for its model, whose answer has been paid for and can still
/// be kept if the database is back by then.
pub fn goes_on() {
    DOING.try_with(|doing| doing.set(Doing::GoesOn)).ok();
}

/// A failure of a request that has started no write is a read's, whatever the
/// statement was: nothing the person asked for can have been saved.
pub fn of_this_request(err: AppError) -> AppError {
    if DOING.try_with(Cell::get) == Ok(Doing::Reading) {
        err.of_a_read()
    } else {
        err
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same waits, shorter: the first knock, and the longest silence.
    const WAITS: (Duration, Duration) = (Duration::from_millis(20), Duration::from_secs(3));

    async fn after(millis: u64, good: bool) -> bool {
        tokio::time::sleep(Duration::from_millis(millis)).await;
        good
    }

    /// An answer that comes long after the first knock is a slow answer.
    #[tokio::test]
    async fn a_slow_database_is_not_a_lost_one() {
        for wait in [0, 200, 600] {
            let answer = listen(WAITS, after(wait, true), || after(0, false)).await;
            assert_eq!(answer, Answer::Heard, "{wait} ms");
        }
        // Even one that is too busy to take another connection.
        let answer = listen(WAITS, after(600, true), std::future::pending::<bool>).await;
        assert_eq!(answer, Answer::Heard);
        let (knock_after, silent_for) = (KNOCK_AFTER.as_secs(), SILENT_FOR.as_secs());
        assert!(knock_after < 5 && silent_for >= 10, "five seconds is slow");
    }

    #[tokio::test]
    async fn a_refused_connection_or_a_long_silence_is_a_loss() {
        let refused = listen(WAITS, std::future::pending(), || after(0, true)).await;
        assert_eq!(refused, Answer::Refused);
        let started = Instant::now();
        let frozen = listen(WAITS, std::future::pending(), || after(0, false)).await;
        assert_eq!(frozen, Answer::Silent);
        assert!(started.elapsed() >= WAITS.1);
        let broken = listen(WAITS, after(0, false), || after(0, false)).await;
        assert_eq!(broken, Answer::Broken);
    }

    /// A line that failed is taken out alone: one opened since stays. And who
    /// waited for a try that failed is told what it was told, whatever that
    /// was, and does not try after it.
    #[tokio::test]
    async fn only_the_line_that_failed_goes_and_one_failed_try_answers_who_waited() {
        let mut db = Db::nowhere();
        db.endpoint = "ws://127.0.0.1:9".into();
        let line = async |heard: Arc<Heard>| -> Pooled {
            let conn = surrealdb::engine::any::connect("mem://").await;
            (Arc::new(conn.expect("a line")), Arc::default(), heard)
        };
        let gave_up = Arc::new(Heard {
            at: std::sync::Mutex::new(Instant::now() - FRESH_FOR * 2),
            asking: Mutex::new(Some(Answer::Refused)),
        });
        for (name, heard) in [("old", gave_up), ("new", Heard::now())] {
            let line = line(heard).await;
            let key = (name.to_string(), As::Server);
            db.pool.lock().await.insert(key, line);
        }
        let gone = db.open_database("old", As::Server).await.err();
        assert_eq!(gone.expect("refused").code, "db.unreachable");
        assert!(!db.pooled_has("old").await);
        assert!(db.pooled_has("new").await);

        let gate = Arc::new(Mutex::new(None));
        let key = ("own".to_string(), As::Server);
        live_lock(&db.live.opening).insert(key, Arc::downgrade(&gate));
        let mut trying = gate.lock().await;
        let waits = db.open_database("own", As::Server);
        let fails = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            *trying = Some((Instant::now(), AppError::busy("db.refused_sign_in")));
            drop(trying);
        };
        let (waited, ()) = tokio::join!(waits, fails);
        assert_eq!(waited.err().expect("told").code, "db.refused_sign_in");
    }

    /// Only a write says that nobody knows, and an assistant's turn is waited
    /// for.
    #[tokio::test]
    async fn what_is_said_of_lost_work_is_what_it_was_doing() {
        let lost = || tokio::time::sleep(Duration::from_millis(50));
        let read = unless_lost(std::future::pending::<()>(), lost()).await;
        assert_eq!(read.expect_err("dropped").code, "db.unreachable");

        let write = async {
            writing();
            std::future::pending::<()>().await;
        };
        let write = unless_lost(write, lost()).await;
        assert_eq!(write.expect_err("dropped").code, "db.outcome_unknown");

        let turn = async {
            goes_on();
            writing();
            after(300, true).await
        };
        assert!(unless_lost(turn, lost()).await.expect("waited for"));
    }

    /// A stopped server and a frozen one, over a real socket.
    #[tokio::test]
    async fn a_server_that_is_gone_is_said_at_once_and_a_frozen_one_in_a_bounded_time() {
        let gone = Db::nowhere().platform().await.err().expect("nobody there");
        assert_eq!(gone.code, "db.unreachable");

        // Accepts the connection and never says a word, as a stopped process
        // does.
        let frozen = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let mut db = Db::nowhere();
        db.endpoint = format!("ws://{}", frozen.local_addr().expect("bound"));
        let started = Instant::now();
        // Two at once wait for the same try, not one after the other.
        let (one, two) = tokio::join!(db.platform(), db.platform());
        for silent in [one, two] {
            assert_eq!(silent.err().expect("silent").code, "db.unreachable");
        }
        let took = started.elapsed();
        assert!(took >= SILENT_FOR && took < SILENT_FOR * 2, "{took:?}");
    }
}
