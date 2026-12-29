use super::users::get_by_id;
use super::*;

// ─────────────────────────── the plumbing ───────────────────────────

/// A session for a person who took one step. Refused when the product or the
/// workspace asks them for a second (spec 035), so that no way in — a
/// password, a mailed code, joining with one — goes round it.
pub(super) async fn open_one_step(
    handle: &Handle,
    user: &User,
    mark: Option<&Mark>,
) -> Result<Grant> {
    if crate::second_step::is_asked_of(handle, &user.id).await? {
        tracing::warn!(
            user = user.id,
            "a way in that takes one step was asked for somebody who is asked for two"
        );
        return Err(AppError::unauthorized("identity.second_step_needed"));
    }
    let grant = open_session(handle, user, "person", false, None, mark).await?;
    // The mistakes are cleared when a session opens, not when the first step
    // is right: a sign-in that waits for a second step clears them when that
    // step is taken (spec 080), or a product counting its own wrong second
    // factor (`count_failure`) never reached five, the right password before
    // each wrong code clearing the count (Yerly Tech's support console, 2026-10-12).
    clear_failures(handle, user).await?;
    Ok(grant)
}

/// Who else may hold what opens a session (`users::who_else_knows`), and, where
/// that is a password, its hash: the password may end while the session opens.
pub(crate) struct Mark {
    pub(super) text: String,
    pub(super) password: Option<String>,
}

/// `mark` says who else may hold what opened it (`users::who_else_knows`); a
/// passkey carries its own.
pub(super) async fn open_session(
    handle: &Handle,
    user: &User,
    kind: &str,
    stepped: bool,
    passkey: Option<&str>,
    mark: Option<&Mark>,
) -> Result<Grant> {
    // A person's session lasts as long as the product says for their role; an
    // agent's as it always has (spec 035).
    let lasts = if kind == "person" {
        session_length(user.role()?)
    } else {
        Duration::days(SESSION_DAYS)
    };
    let (token, expires_at) = open_bound(handle, user, kind, lasts, stepped, passkey, mark).await?;
    tracing::info!(user = user.id, kind, "signed in");
    Ok(Grant {
        token,
        expires_at,
        user: user.clone(),
    })
}

/// A sign-in that waits for its second step (spec 031): a session that the
/// door alone answers, for as long as the product waits. It keeps the mark of
/// the first step for the session the second one opens.
pub(crate) async fn open_waiting(
    handle: &Handle,
    user: &User,
    lasts: Duration,
    mark: Option<&Mark>,
) -> Result<(String, DateTime<Utc>)> {
    open_bound(handle, user, "waiting", lasts, false, None, mark).await
}

/// A person's session, made ready to be written inside the transaction that
/// checks what opens it (spec 080): the second step's last write opens it in
/// the same breath as it checks that the sign-in waiting for it was not ended,
/// so a new password landing between the two either ends the sign-in first or
/// ends this session with the others.
pub(crate) struct Opening {
    token: String,
    id: String,
    expires_at: DateTime<Utc>,
    stepped: bool,
    proven_at: DateTime<Utc>,
}

/// The statement that writes an `Opening`, with `$user`, the sign-in that
/// waited in `$waiting`, whose mark it keeps, and the binds `Opening::bind`
/// adds.
pub(crate) const OPEN_SESSION: &str = "CREATE type::record('session', $opening_id) SET
         token_hash = $opening_hash, user = type::record('app_user', $user),
         kind = 'person', expires_at = type::datetime($opening_expires),
         stepped = $opening_stepped, proven_at = <datetime> $opening_proven,
         opened_by = type::record('session', $waiting).opened_by;";

impl Opening {
    /// A person's session, as long as their role's, proved now by the step
    /// that opened it.
    pub(crate) fn person(handle: &Handle, user: &User, stepped: bool) -> Result<Self> {
        Ok(Self {
            token: random_token(),
            id: crate::ids::new_id(),
            expires_at: Utc::now() + session_length(user.role()?),
            stepped,
            proven_at: handle.now(),
        })
    }

    pub(crate) fn bind<'a>(&self, guarded: crate::db::Guarded<'a>) -> crate::db::Guarded<'a> {
        guarded
            .bind("opening_id", &self.id)
            .bind("opening_hash", digest(&self.token))
            .bind("opening_expires", self.expires_at.to_rfc3339())
            .bind("opening_stepped", self.stepped)
            .bind("opening_proven", self.proven_at.to_rfc3339())
    }

    /// What the person is handed once the transaction committed.
    pub(crate) fn granted(self, user: &User) -> Grant {
        tracing::info!(user = user.id, kind = "person", "signed in");
        Grant {
            token: self.token,
            expires_at: self.expires_at,
            user: user.clone(),
        }
    }
}

/// What an account may do, read again while a session of it opens.
#[derive(Debug, Deserialize, SurrealValue)]
struct MayDo {
    role: String,
    added: Option<Vec<String>>,
    delegation: Option<Delegation>,
    password_hash: Option<String>,
}

async fn open_bound(
    handle: &Handle,
    user: &User,
    kind: &str,
    lasts: Duration,
    stepped: bool,
    passkey: Option<&str>,
    mark: Option<&Mark>,
) -> Result<(String, DateTime<Utc>)> {
    let token = random_token();
    let expires_at = Utc::now() + lasts;
    let id = crate::ids::new_id();
    // What the account may do is read again once the session stands. A role, a
    // permission or a delegation changed before that is seen here, and one
    // changed after ends this session if it ends the others, so a sign-in let
    // through as staff never opens an owner. The same goes for a password with a
    // mark, which ends as whoever gave it stops being an owner.
    let mut response = handle
        .conn()
        .query(
            "LET $credential = IF $passkey = NONE { '' }
                 ELSE { type::record('passkey', $passkey).credential ?? '' };
             CREATE type::record('session', $id) SET
                 token_hash = $hash, user = type::record('app_user', $user),
                 kind = $kind, expires_at = $expires, stepped = $stepped,
                 proven_at = $proven,
                 opened_by = IF string::starts_with($credential, '{\"given\":\"')
                     THEN 'given:' + string::split($credential, '\"')[3] ELSE $mark END,
                 passkey = IF $passkey = NONE THEN NONE
                           ELSE type::record('passkey', $passkey) END;
             SELECT role, added, delegation, password_hash FROM type::record('app_user', $user);",
        )
        .bind(("id", id.clone()))
        .bind(("hash", digest(&token)))
        .bind(("user", user.id.clone()))
        .bind(("kind", kind.to_string()))
        .bind(("expires", expires_at))
        .bind(("stepped", stepped))
        .bind(("proven", handle.now()))
        .bind(("passkey", passkey.map(str::to_string)))
        .bind(("mark", mark.map(|mark| mark.text.clone())))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let offered = mark.and_then(|mark| mark.password.as_deref());
    let now: Option<MayDo> = response.take(2).map_err(AppError::from)?;
    if now.is_none_or(|now| {
        now.role != user.role
            || now.added != user.added
            || now.delegation != user.delegation
            || offered.is_some_and(|hash| !now.password_hash.unwrap_or_default().ends_with(hash))
    }) {
        handle
            .conn()
            .query("UPDATE type::record('session', $id) SET revoked_at = time::now()")
            .bind(("id", id))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
        tracing::info!(
            user = user.id,
            "what an account may do changed during a sign-in"
        );
        return Err(bad_credentials());
    }
    // An invitation to two-step sign-in, once, when the workspace asked and
    // this person has no app yet (spec 178). The session is already open:
    // a mail that cannot be queued does not keep them out.
    if kind == "person"
        && let Err(err) = crate::password::invite_if_asked(handle, user).await
    {
        tracing::warn!(code = %err.code, "could not invite a person to two-step sign-in");
    }
    Ok((token, expires_at))
}

/// An access token for a connector (spec 036): an agent's session for the
/// person who agreed, naming the connector, for as long as `lasts`. A person
/// who may no longer sign in gets none.
pub(crate) async fn open_for_a_connector(
    handle: &Handle,
    user_id: &str,
    connector: &str,
    lasts: Duration,
    mark: Option<&str>,
) -> Result<(String, DateTime<Utc>)> {
    let user = get_by_id(handle, user_id).await?;
    if !user.state()?.may_sign_in() {
        return Err(AppError::unauthorized("identity.disabled"));
    }
    let token = random_token();
    let expires_at = Utc::now() + lasts;
    handle
        .conn()
        .query(
            "CREATE type::record('session', $id) SET
                 token_hash = $hash, user = type::record('app_user', $user),
                 kind = 'agent', subject = $subject, expires_at = $expires,
                 opened_by = $mark",
        )
        .bind(("id", crate::ids::new_id()))
        .bind(("hash", digest(&token)))
        .bind(("user", user.id.clone()))
        .bind(("subject", format!("connector:{connector}")))
        .bind(("mark", mark.map(str::to_string)))
        .bind(("expires", expires_at))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok((token, expires_at))
}

/// End every access token a connector holds (spec 036): what disconnecting it
/// does, besides refusing its refresh tokens.
pub(crate) async fn end_connector_sessions(handle: &Handle, connector: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE subject = $subject AND revoked_at = NONE",
        )
        .bind(("subject", format!("connector:{connector}")))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// Whether this person may try to sign in at all.
///
/// A closed account and a locked one answer exactly like an address nobody has.
/// Saying "locked" tells a stranger that the address exists, which is the
/// thing every other refusal on this path is careful not to say; and saying it
/// while the account is being guessed at tells the guesser when to come back.
/// The reason is written to the log for the person who can act on it.
pub(super) fn guard_can_sign_in(user: &User) -> Result<()> {
    if !user.state()?.may_sign_in() {
        tracing::info!(user = user.id, "a closed account tried to sign in");
        return Err(bad_credentials());
    }
    if user.locked_now() {
        tracing::warn!(user = user.id, "a locked account tried to sign in");
        return Err(bad_credentials());
    }
    Ok(())
}

/// How many of one account's passwords may be compared at once (spec 080):
/// enough for a person's own devices and a team's walks signing in together,
/// few enough that a burst is a handful of guesses rather than two hundred.
/// With the five a lock takes, a burst at one account compares at most
/// fifteen passwords before it is locked.
pub const AT_ONCE: i64 = 10;

/// One more of this account's passwords about to be compared, and whether it
/// may be: not while the account is locked, and not while `AT_ONCE` are being
/// compared already. A lock that has run out is cleared first, so the first
/// mistake after a lockout is the first mistake rather than the sixth. A
/// count whose last start is a minute old belongs to requests that are gone.
pub(super) async fn start_trying(handle: &Handle, user: &User) -> Result<bool> {
    // In one transaction, so the lock this reads is the one the count it
    // writes is weighed against: -1 for a live lock, or how many are being
    // compared now, this one included.
    let mut committed = handle
        .guarded(
            "UPDATE type::record('app_user', $id)
                 SET failed_attempts = 0, locked_until = NONE
                 WHERE locked_until IS NOT NONE AND locked_until <= time::now();
             LET $row = (UPDATE type::record('app_user', $id) SET
                 trying = IF trying_at = NONE OR trying_at < time::now() - 1m THEN 1
                          ELSE (trying ?? 0) + 1 END,
                 trying_at = time::now()
                 RETURN trying, locked_until);
             RETURN IF $row[0].locked_until != NONE THEN -1 ELSE $row[0].trying END;",
        )
        .bind("id", &user.id)
        .run()
        .await?;
    let trying: Option<i64> = committed.answer()?;
    // -1, a live lock, is outside the range as surely as eleven at once.
    let trying = trying.unwrap_or(-1);
    if !(1..=AT_ONCE).contains(&trying) {
        tracing::warn!(
            user = user.id,
            trying,
            "a password was refused before it was compared"
        );
        done_trying(handle, user, Tried::NotCompared).await?;
        return Ok(false);
    }
    Ok(true)
}

/// How a compare that `start_trying` let through ended.
pub(super) enum Tried {
    /// Refused before it was compared: taken off the count, and nothing else.
    NotCompared,
    /// A wrong password: a mistake counted.
    Wrong,
    /// The right one: taken off, the mistakes left for the session that
    /// opens to clear.
    Right,
}

/// A compare finished: taken off the count of those being compared, and,
/// wrong, counted as a mistake in the same transaction, with whether it was
/// the one that locked the account. Taken off first and counted after, a
/// slot freed between the two let another compare start against a count that
/// did not yet hold this mistake: twenty-three were compared in the
/// rehearsal, where fifteen may be.
pub(super) async fn done_trying(handle: &Handle, user: &User, tried: Tried) -> Result<bool> {
    let body = match tried {
        // A right one clears nothing yet: the mistakes go when a session
        // opens (`open_one_step`, `second_step::finish`).
        Tried::Right | Tried::NotCompared => {
            "UPDATE type::record('app_user', $id)
                 SET trying = math::max([0, (trying ?? 1) - 1]);
             RETURN false;"
        }
        Tried::Wrong => {
            "UPDATE type::record('app_user', $id)
                 SET failed_attempts = 0, locked_until = NONE
                 WHERE locked_until IS NOT NONE AND locked_until <= time::now();
             UPDATE type::record('app_user', $id)
                 SET trying = math::max([0, (trying ?? 1) - 1]), failed_attempts += 1;
             LET $locked = (UPDATE type::record('app_user', $id)
                 SET locked_until = time::now() + 15m
                 WHERE failed_attempts >= $limit AND locked_until IS NONE
                 RETURN VALUE id);
             RETURN array::len($locked) > 0;"
        }
    };
    let mut committed = handle
        .guarded(body)
        .bind("id", &user.id)
        .bind("limit", MAX_FAILED_SIGN_INS)
        .run()
        .await?;
    let locked: Option<bool> = committed.answer()?;
    let locked = locked.unwrap_or(false);
    if locked {
        tracing::warn!(user = user.id, "account locked");
    }
    Ok(locked)
}

/// Count one wrong answer a product checked itself against this account's
/// lock, the way a wrong password is counted, and say whether it was the one
/// that locked it (spec 080): the console's one-screen sign-in counts a wrong
/// code from the app here. The platform's own second step does not: five
/// wrong codes end the sign-in, and the account is not locked (ADR 0030).
pub async fn count_failure(handle: &Handle, user_id: &str) -> Result<bool> {
    let user = get_by_id(handle, user_id).await?;
    note_failure(handle, &user).await
}

/// Count one wrong answer, and say whether it was the one that locked the
/// account. The door writes that fact into the chain; nobody says it to the
/// person at the keyboard.
async fn note_failure(handle: &Handle, user: &User) -> Result<bool> {
    // Counted by the database, not by adding one to what this request read. Two
    // guesses arriving together each add one; a count read in Rust and written
    // back would let a hundred parallel guesses land as one. And a lock that has
    // run out is cleared before counting, so the first mistake after a lockout
    // is the first mistake rather than the sixth.
    //
    // One transaction, as `done_trying` counts. The three statements each
    // committed on their own and were run again whole when one collided, so a
    // count that had already landed landed twice and an account could lock
    // before its fifth mistake (the company's SurrealDB notes, 2026-10-15;
    // measured on 3.3.4: outside BEGIN … COMMIT, a statement before the one
    // that fails stays written).
    let mut committed = handle
        .guarded(
            "UPDATE type::record('app_user', $id)
                 SET failed_attempts = 0, locked_until = NONE
                 WHERE locked_until IS NOT NONE AND locked_until <= time::now();
             UPDATE type::record('app_user', $id) SET failed_attempts += 1;
             LET $locked = (UPDATE type::record('app_user', $id)
                 SET locked_until = time::now() + 15m
                 WHERE failed_attempts >= $limit AND locked_until IS NONE
                 RETURN VALUE id);
             RETURN array::len($locked) > 0;",
        )
        .bind("id", &user.id)
        .bind("limit", MAX_FAILED_SIGN_INS)
        .run()
        .await?;
    let locked: Option<bool> = committed.answer()?;
    let locked = locked.unwrap_or(false);
    if locked {
        tracing::warn!(user = user.id, "account locked");
    }
    Ok(locked)
}

/// Run a write that must not go missing when two requests touch the same
/// record at the same moment. The database refuses one of them, and that one
/// tries again rather than going uncounted. Any other failure is returned.
///
/// One statement only. A call of several belongs in `Handle::guarded`, whose
/// transaction a collision leaves unwritten: run again here, the statements
/// that had already committed would commit twice.
pub(super) async fn retrying_on_conflict<F, Fut>(mut run: F) -> Result<surrealdb::IndexedResults>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = surrealdb::Result<surrealdb::IndexedResults>>,
{
    let started = std::time::Instant::now();
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        match run().await.and_then(|response| response.check()) {
            Ok(response) => return Ok(response),
            Err(err)
                if crate::db::worth_another_try(attempt, started)
                    && looks_like_a_conflict(&err.to_string()) =>
            {
                tokio::time::sleep(crate::db::pause_before(attempt)).await;
            }
            Err(err) => return Err(crate::db::spent(AppError::from(err))),
        }
    }
}

/// Whether a database error is two writers colliding, which is worth another
/// try, rather than something that will fail the same way again.
pub(crate) fn looks_like_a_conflict(text: &str) -> bool {
    let text = text.to_lowercase();
    text.contains("conflict") || text.contains("retry") || text.contains("resource busy")
}

async fn clear_failures(handle: &Handle, user: &User) -> Result<()> {
    // Nothing to clear, nothing written: the account's row is the one every
    // sign-in and every mistake on this account touches, and a write that
    // changes nothing still collides with one that does.
    if user.failed_attempts == 0 && user.locked_until.is_none() {
        return Ok(());
    }
    // And a write that has something to clear tries again when it collides,
    // as counting a mistake does: the right password is never answered
    // "somebody else changed this" because a wrong one landed beside it (the
    // browser walks, side by side as one account, 2026-09-28).
    retrying_on_conflict(|| {
        handle
            .conn()
            .query(
                "UPDATE type::record('app_user', $id)
                 SET failed_attempts = 0, locked_until = NONE
                 WHERE failed_attempts > 0 OR locked_until IS NOT NONE",
            )
            .bind(("id", user.id.clone()))
            .into_future()
    })
    .await?;
    Ok(())
}
