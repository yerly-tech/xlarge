use super::opening::{
    Mark, Tried, done_trying, guard_can_sign_in, open_one_step, open_session, start_trying,
};
use super::users::mark_of_who_saw;
use super::*;

/// What somebody offered at the door.
pub enum Credential<'a> {
    Password(&'a str),
    Code(&'a str),
}

/// Sign in with either, and say whether this attempt was the one that locked
/// the account.
///
/// The door needs both answers: one for the caller, and one for the chain,
/// because locking somebody out of their own workspace is a change to that
/// workspace and belongs in it. Only the counting knows which attempt crossed
/// the line, and the refusal cannot carry it: `identity.bad_credentials` is the
/// same answer for a wrong password, an address nobody has and a locked
/// account, and it stays that way. `sign_in` and `sign_in_with_code` are this
/// with the second answer thrown away.
pub async fn sign_in_at_the_door(
    handle: &Handle,
    email: &str,
    offered: Credential<'_>,
) -> (Result<Grant>, bool) {
    let mut locked = false;
    let grant = match first_step(handle, email, offered, &mut locked).await {
        Ok((user, mark)) => open_one_step(handle, &user, mark.as_ref()).await,
        Err(refused) => Err(refused),
    };
    (grant, locked)
}

/// `sign_in_at_the_door`, for a product that lets a person or a workspace ask
/// for the second step (spec 035): a right first step opens a session, or,
/// for somebody who has an app or whose workspace requires one, the sign-in
/// that waits for the app's code as spec 031's does.
pub async fn sign_in_as_asked(
    handle: &Handle,
    email: &str,
    offered: Credential<'_>,
) -> (Result<Opened>, bool) {
    let mut locked = false;
    let opened = match first_step(handle, email, offered, &mut locked).await {
        Ok((user, mark)) => match crate::second_step::is_asked_of(handle, &user.id).await {
            Ok(true) => crate::second_step::hold(handle, &user, mark.as_ref())
                .await
                .map(Opened::Waiting),
            Ok(false) => open_session(handle, &user, "person", false, None, mark.as_ref())
                .await
                .map(Opened::Session),
            Err(err) => Err(err),
        },
        Err(refused) => Err(refused),
    };
    (opened, locked)
}

/// A person a single sign-on provider vouched for (spec 074), opened as the
/// workspace asks: a session, or the sign-in that waits for the second step.
/// The provider proved the address, as a mailed code does, so an invited
/// person finishes joining here. A closed or locked account is refused as at
/// every other door.
pub async fn sign_in_vouched_for(handle: &Handle, user: &User) -> Result<Opened> {
    guard_can_sign_in(user)?;
    handle
        .conn()
        .query("UPDATE type::record('app_user', $id) SET state = 'active' WHERE state = 'invited'")
        .bind(("id", user.id.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    if crate::second_step::is_asked_of(handle, &user.id).await? {
        crate::second_step::hold(handle, user, None)
            .await
            .map(Opened::Waiting)
    } else {
        open_session(handle, user, "person", false, None, None)
            .await
            .map(Opened::Session)
    }
}

/// A user-verified passkey is both factors, so it opens the same session as
/// every other way in, already stepped and tied to that one credential.
pub(crate) async fn sign_in_with_passkey(
    handle: &Handle,
    user: &User,
    passkey: &str,
    user_verified: bool,
) -> Result<Opened> {
    guard_can_sign_in(user)?;
    if !user_verified {
        return Err(AppError::unauthorized("identity.bad_credentials"));
    }
    handle
        .conn()
        .query("UPDATE type::record('app_user', $id) SET state = 'active' WHERE state = 'invited'")
        .bind(("id", user.id.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    open_session(handle, user, "person", true, Some(passkey), None)
        .await
        .map(Opened::Session)
}

/// `sign_in_at_the_door`, for a product whose people sign in with a second
/// step (spec 031): a right first step opens no session, only a sign-in that
/// waits ten minutes for a code from the person's authenticator app, and
/// says which screen to open — the code, or setting the app up first.
pub async fn sign_in_for_a_second_step(
    handle: &Handle,
    email: &str,
    offered: Credential<'_>,
) -> (Result<crate::second_step::Held>, bool) {
    let mut locked = false;
    let held = match first_step(handle, email, offered, &mut locked).await {
        Ok((user, mark)) => crate::second_step::hold(handle, &user, mark.as_ref()).await,
        Err(refused) => Err(refused),
    };
    (held, locked)
}

/// Whose a right password or code is, and the mark of somebody else who may
/// have offered it (`users::who_else_knows`), with every refusal and every count the
/// door keeps; what it opens is the caller's.
async fn first_step(
    handle: &Handle,
    email: &str,
    offered: Credential<'_>,
    locked: &mut bool,
) -> Result<(User, Option<Mark>)> {
    match offered {
        Credential::Password(password) => with_password(handle, email, password, locked).await,
        Credential::Code(code) => with_code(handle, email, code, locked).await,
    }
}

/// Sign in with a password.
///
/// Every refusal answers `identity.bad_credentials`, whether the e-mail is
/// unknown, the password is wrong or the account has none. A message that says
/// which is a message that tells a stranger who works here.
pub async fn sign_in(handle: &Handle, email: &str, password: &str) -> Result<Grant> {
    let mut ignored = false;
    let (user, mark) = with_password(handle, email, password, &mut ignored).await?;
    open_one_step(handle, &user, mark.as_ref()).await
}

/// `locked` is set when this attempt is the one that took the account out of
/// use, which is a fact for the chain and never for the caller.
async fn with_password(
    handle: &Handle,
    email: &str,
    password: &str,
    locked: &mut bool,
) -> Result<(User, Option<Mark>)> {
    let email = normalise_email(email);
    let Some(user) = find_by_email(handle, &email).await? else {
        // Hash anyway, so that an unknown e-mail costs what a known one costs.
        let _ = hash_password(password);
        return Err(bad_credentials());
    };
    if let Err(refused) = guard_can_sign_in(&user) {
        // The same work as a real attempt, so a locked account is not told apart
        // from an open one by how quickly the answer comes back.
        let _ = hash_password(password);
        return Err(refused);
    }

    let stored = password_of(handle, &user.id).await?;
    let Some((mark, stored)) = stored else {
        let _ = hash_password(password);
        return Err(bad_credentials());
    };
    // Counted before it is compared (spec 080). The lock was read when the
    // account was, before the slow compare, and counted after it, so two
    // hundred wrong passwords at once from two hundred addresses were all
    // compared before the first was counted (a security audit, 2026-10-11).
    if !start_trying(handle, &user).await? {
        let _ = hash_password(password);
        return Err(bad_credentials());
    }
    if !verify_password(password, &stored) {
        *locked = done_trying(handle, &user, Tried::Wrong).await?;
        return Err(bad_credentials());
    }
    done_trying(handle, &user, Tried::Right).await?;
    let mark = mark.map(|text| Mark {
        text,
        password: Some(stored),
    });
    Ok((user, mark))
}

/// What is stored for an invitation's code: the code and the role it was given
/// for together, so it is no code at all once the account has another role,
/// whatever changed it.
fn digest_for_role(code: &str, role: &str) -> String {
    digest(&["invitation", role, code].join("\n"))
}

/// The start of the id of every code somebody was shown for this account. The
/// one who was shown it follows a colon, which marks what the code opens.
fn shown_codes(user: &str) -> String {
    format!("invite-{user}")
}

/// Whether an invitation still has a code that opens it.
pub(crate) async fn has_living_invitation_code(handle: &Handle, user: &User) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::len(SELECT VALUE id FROM login_code
                 WHERE user = type::record('app_user', $user)
                   AND string::starts_with(<string> record::id(id), $shown)
                   AND used_at IS NONE AND expires_at > time::now() AND attempts < $limit) > 0",
        )
        .bind(("user", user.id.clone()))
        .bind(("shown", shown_codes(&user.id)))
        .bind(("limit", MAX_CODE_ATTEMPTS))
        .await
        .map_err(AppError::from)?;
    let living: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(living == Some(true))
}

/// One replaceable code for an account nothing else opens, shown to `by`, and
/// so to whoever else could be signed in as them,
/// separate from codes sent to the account's own address. The account is read
/// again, at the version we authorised, and waits for the code from here on. A
/// lock goes too: it counts wrong passwords, and there is no password.
pub(crate) async fn invitation_code(
    handle: &Handle,
    user: &User,
    by: &Principal,
) -> Result<String> {
    let shown = shown_codes(&user.id);
    loop {
        let code = six_digits();
        let replaced: Option<bool> = handle
            .guarded(concat!(
                who_else_knows!(),
                "LET $who = type::record('app_user', $user);
                 LET $waits = (SELECT VALUE id FROM $who
                     WHERE state IN ['invited', 'active'] AND version = $version AND !",
                keeps_a_way_in!(),
                " AND !",
                is_signed_in!(),
                ");
                 IF array::len($waits) = 0 {
                     THROW '{\"code\":\"identity.invitation_unavailable\"}';
                 };
                 LET $old = (SELECT id, code_hash FROM login_code WHERE user = $who
                     AND string::starts_with(<string> record::id(id), $shown));
                 LET $fresh = !($hash IN $old.code_hash);
                 IF $fresh {
                     DELETE $old.id;
                     CREATE type::record('login_code',
                             $shown + ':' + string::slice($mark, 6)) SET user = $who,
                         code_hash = $hash, expires_at = <datetime>$expires;
                     UPDATE $who SET state = 'invited', failed_attempts = 0, locked_until = NONE;
                 };
                 RETURN $fresh;",
            ))
            .bind("user", &user.id)
            .bind("version", user.version)
            .bind("shown", &shown)
            .bind("from", given_by(by))
            .bind("hash", digest_for_role(&code, &user.role))
            .bind("expires", Utc::now() + Duration::minutes(CODE_MINUTES))
            .run()
            .await?
            .answer()?;
        if replaced == Some(true) {
            return Ok(code);
        }
    }
}

/// Ask for a six-digit code. The code is returned to the caller, which hands it
/// to whatever delivers e-mail; it is stored only as a digest.
///
/// An unknown e-mail is answered exactly like a known one, and no code is made.
/// The caller cannot tell the difference and neither can a stranger.
pub async fn request_code(handle: &Handle, email: &str) -> Result<Option<Code>> {
    let email = normalise_email(email);
    let Some(user) = find_by_email(handle, &email).await? else {
        return Ok(None);
    };
    if !user.state()?.may_sign_in() || user.locked_now() {
        return Ok(None);
    }

    let code = six_digits();
    let expires_at = Utc::now() + Duration::minutes(CODE_MINUTES);
    handle
        .conn()
        .query(
            "CREATE type::record('login_code', $id) SET
                 code_hash = $hash, user = type::record('app_user', $user),
                 expires_at = $expires",
        )
        .bind(("id", crate::ids::new_id()))
        .bind(("hash", digest(&code)))
        .bind(("user", user.id.clone()))
        .bind(("expires", expires_at))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;

    Ok(Some(Code {
        email,
        code,
        expires_at,
        user: Some(user.id),
    }))
}

/// What stands in the audit chain where somebody typed an address (spec 014,
/// the company's C2). The chain can never forget, so it never holds what a
/// stranger typed at the door: the same address gives the same pseudonym in
/// this workspace, which lets an auditor see one caller try ten times, and a
/// different one in any other workspace, whose key is its own.
pub async fn pseudonym(handle: &Handle, email: &str) -> Result<String> {
    let secret = door_key(handle).await?;
    let keyed = [secret.as_str(), "\n", normalise_email(email).as_str()].concat();
    Ok(["p_", &digest(&keyed)[..20]].concat())
}

/// The workspace's key for pseudonyms: read, and made only the first time.
///
/// It was `UPSERT … SET secret = secret ?? $fresh` on every call: a write to
/// one row from every request for a code, so two people asking at the same
/// moment collided on it and one was answered `db.conflict` (Yerly,
/// 2026-10-06). No request writes it once it exists; the first `CREATE` is the
/// only write, and the one that loses a race to make it reads the winner's.
async fn door_key(handle: &Handle) -> Result<String> {
    let read = || async {
        let mut found = handle
            .conn()
            .query("SELECT VALUE secret FROM door_key:pseudonym")
            .await
            .map_err(AppError::from)?;
        let secret: Vec<String> = found.take(0).map_err(AppError::from)?;
        Ok::<Option<String>, AppError>(secret.into_iter().next())
    };
    if let Some(secret) = read().await? {
        return Ok(secret);
    }
    let made = handle
        .conn()
        .query("CREATE door_key:pseudonym SET secret = $fresh RETURN VALUE secret")
        .bind(("fresh", random_token()))
        .await
        .and_then(|response| response.check());
    if let Err(err) = made {
        // Somebody made it first: theirs is the key.
        tracing::debug!(
            kind = err.kind_str(),
            code = %crate::error::map_database_error(&err).code,
            "the door's key was made by another request"
        );
    }
    read()
        .await?
        .ok_or_else(|| AppError::internal("identity.no_door_key"))
}

/// Ask for a code where anybody may make an account (spec 014: an
/// account opens only once its code comes back). An address with an
/// account gets its sign-in code; one without gets a code to join, and nothing
/// is made for it but the code, kept under the address's pseudonym.
pub async fn request_code_to_join(handle: &Handle, email: &str) -> Result<Option<Code>> {
    let email = normalise_email(email);
    if find_by_email(handle, &email).await?.is_some() {
        return request_code(handle, &email).await;
    }
    let code = six_digits();
    let expires_at = Utc::now() + Duration::minutes(CODE_MINUTES);
    handle
        .conn()
        .query(
            "CREATE type::record('join_code', $id) SET
                 address = $address, code_hash = $hash, expires_at = $expires",
        )
        .bind(("id", crate::ids::new_id()))
        .bind(("address", pseudonym(handle, &email).await?))
        .bind(("hash", digest(&code)))
        .bind(("expires", expires_at))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(Some(Code {
        email,
        code,
        expires_at,
        user: None,
    }))
}

/// Spend a code where anybody may make an account. An address with one signs
/// in as `sign_in_with_code` does; one without becomes an account now, with
/// the name and role the product gives it, active because the code proved the
/// address. A wrong or late code makes nothing, and five wrong ones spend
/// every live code for that address, as on the sign-in door.
pub async fn join_with_code(
    handle: &Handle,
    email: &str,
    code: &str,
    name: &str,
    role: Role,
) -> Result<Grant> {
    let email = normalise_email(email);
    if find_by_email(handle, &email).await?.is_some() {
        return sign_in_with_code(handle, &email, code).await;
    }
    let address = pseudonym(handle, &email).await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, created_at FROM join_code
             WHERE address = $address AND used_at IS NONE
               AND expires_at > time::now() AND code_hash = $hash
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(("address", address.clone()))
        .bind(("hash", digest(code)))
        .await
        .map_err(AppError::from)?;
    let found: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let Some(found) = found else {
        // One transaction, for the reason in `note_failure`: a wrong code
        // counted twice spends the code early.
        handle
            .guarded(
                "UPDATE join_code SET attempts += 1
                     WHERE address = $address AND used_at IS NONE;
                 DELETE join_code WHERE attempts >= $limit;",
            )
            .bind("address", &address)
            .bind("limit", MAX_CODE_ATTEMPTS)
            .run()
            .await?;
        return Err(bad_credentials());
    };
    let id = found
        .get("id")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    // Spent before the account is made: a second request with the same code
    // finds nothing to spend rather than a second account to make.
    let mut spent = handle
        .conn()
        .query(
            "UPDATE type::record('join_code', $id) SET used_at = time::now()
             WHERE used_at IS NONE RETURN VALUE record::id(id)",
        )
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let spent: Vec<String> = spent.take(0).map_err(AppError::from)?;
    if spent.is_empty() {
        return Err(bad_credentials());
    }
    let user = create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: name.to_string(),
            role,
            password: None,
        },
    )
    .await?;
    handle
        .conn()
        .query("UPDATE type::record('app_user', $id) SET state = 'active' WHERE state = 'invited'")
        .bind(("id", user.id.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    open_one_step(handle, &user, None).await
}

/// Spend a code and receive a session.
pub async fn sign_in_with_code(handle: &Handle, email: &str, code: &str) -> Result<Grant> {
    let mut ignored = false;
    let (user, mark) = with_code(handle, email, code, &mut ignored).await?;
    open_one_step(handle, &user, mark.as_ref()).await
}

/// `locked` is set when this attempt is the one that took the account out of
/// use, exactly as on the password door.
async fn with_code(
    handle: &Handle,
    email: &str,
    code: &str,
    locked: &mut bool,
) -> Result<(User, Option<Mark>)> {
    let email = normalise_email(email);
    let Some(user) = find_by_email(handle, &email).await? else {
        return Err(bad_credentials());
    };
    guard_can_sign_in(&user)?;
    let shown = shown_codes(&user.id);

    // Every live code of this person takes the guess in the transaction that
    // looks the code up, and one past its five matches nothing (spec 080):
    // looked up first and counted after, two hundred guesses at once were all
    // looked up before the first was counted. A wrong guess counts against the
    // codes and not the account: the code is what limits itself, and the
    // account lock is the password's (ADR 0030; measured 2026-09-29 in Yerly,
    // where anyone who knew an address could lock it for fifteen minutes with
    // five wrong codes, registration being open). The code that matched is
    // spent in the same transaction, so two people typing it at once open one
    // session.
    let mut committed = handle
        .guarded(
            // `created_at` is in the projection because it is in the ORDER BY:
            // the engine sorts on what it selected, and refuses to sort on
            // anything else.
            "UPDATE login_code SET attempts += 1
                 WHERE user = type::record('app_user', $user)
                   AND used_at IS NONE AND expires_at > time::now();
             LET $who = type::record('app_user', $user);
             LET $pending = (SELECT VALUE id FROM $who WHERE state = 'invited' AND role = $role);
             LET $found = (SELECT record::id(id) AS id, created_at FROM login_code
                 WHERE user = type::record('app_user', $user)
                   AND used_at IS NONE AND expires_at > time::now()
                   AND IF string::starts_with(<string> record::id(id), $shown)
                       THEN code_hash = $for_role AND array::len($pending) > 0
                       ELSE code_hash = $hash END
                   AND attempts <= $limit
                 ORDER BY created_at DESC LIMIT 1);
             IF array::len($found) = 0 {
                 DELETE login_code WHERE user = type::record('app_user', $user)
                     AND attempts >= $limit;
             } ELSE {
                 UPDATE type::record('login_code', $found[0].id) SET used_at = time::now();
                 UPDATE $who SET state = 'active' WHERE state = 'invited';
             };
             RETURN $found[0].id;",
        )
        .bind("user", &user.id)
        .bind("hash", digest(code))
        .bind("role", &user.role)
        .bind("for_role", digest_for_role(code, &user.role))
        .bind("shown", &shown)
        .bind("limit", MAX_CODE_ATTEMPTS)
        .run()
        .await?;
    let spent: Option<String> = committed.answer()?;
    let Some(spent) = spent else {
        *locked = false;
        return Err(bad_credentials());
    };
    // A code sent to the address reached its person alone. One that was shown
    // says to whom, or, made by an earlier build, only that it was.
    let mark = spent.strip_prefix(&shown).map(|who| Mark {
        text: mark_of_who_saw(who.strip_prefix(':').unwrap_or_default()),
        password: None,
    });
    Ok((user, mark))
}
