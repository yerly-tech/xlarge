//! The second step (spec 031): a six-digit code from an authenticator app,
//! after a right password or e-mailed code, for a product that turns it on.
//!
//! Built once, here, so that a product turns it on rather than writing a third
//! way in (ADR 0010). What the first step opens in such a product is not a
//! session but a sign-in that can do one thing — take the second step — for
//! ten minutes. A right code from the app turns it into a session; five wrong
//! ones end it, and the account is not locked (the rule of ADR 0030).
//!
//! The app's secret is kept sealed with a key the server reads from its
//! secrets, which never enters the database, a takeout, a log or the chain.
//! An account that has an app is never given another one by signing in: a
//! stranger with the mailbox would otherwise add their own. Only the
//! operator's command takes an app away.
//!
//! The codes are RFC 6238's: HMAC-SHA-1, six digits, thirty seconds — what
//! Apple's Passwords app and the other authenticator apps take.
//!
//! A product that leaves the step off may still keep apps (spec 035): a
//! person turns theirs on from their account, and an owner may require one of
//! everybody in the workspace. Such a person's sign-in then waits for the
//! app's code exactly as it does in a product that turns it on for everybody.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::hmac;
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::{self, User};

/// What this server does with the second step, said once at boot by the door
/// from the product it serves (spec 035).
#[derive(Clone, Copy)]
pub struct Served {
    /// The key a person's app is sealed with here, if the server has one.
    pub key: fn() -> Option<&'static Key>,
    /// Whether the product asks everybody for the step (spec 031).
    pub everybody: fn() -> bool,
    /// The name an app shows the entry under.
    pub issuer: fn() -> String,
}

static SERVED: std::sync::OnceLock<Served> = std::sync::OnceLock::new();

/// Say it. Once: a second call is ignored, so every test fixture may say it.
pub fn serve(served: Served) {
    let _ = SERVED.set(served);
}

/// The key a person's own app is sealed with on this server, if it has one.
/// Without one no app is kept, and no owner can require one.
pub fn key() -> Option<&'static Key> {
    SERVED.get().and_then(|served| (served.key)())
}

/// Whether the product asks everybody for the step.
pub fn for_everybody() -> bool {
    SERVED.get().is_some_and(|served| (served.everybody)())
}

fn issuer() -> String {
    SERVED
        .get()
        .map_or_else(|| "Yerly".to_string(), |served| (served.issuer)())
}

fn no_key() -> AppError {
    AppError::new("identity.second_step_no_key")
}

/// How long a thirty-second step is.
pub const STEP_SECONDS: i64 = 30;
/// How long a sign-in waits for its second step, as long as an e-mailed code
/// lives (spec 031, question 3).
pub const WAIT_MINUTES: i64 = 10;
/// Wrong codes that end a sign-in.
pub const WRONG_CODES: i64 = 5;
/// The secret's length: 160 bits, the size RFC 4226 recommends for SHA-1.
pub const SECRET_BYTES: usize = 20;

/// The screen a sign-in waiting for its second step is shown: the code, or
/// setting the app up first.
pub const ENTER: &str = "auth.second-step";
pub const SET_UP: &str = "auth.second-step-setup";

/// The key that seals every secret on this server.
///
/// Read from the server's secrets folder, never from the database: a copy of
/// the database alone opens no app.
pub struct Key {
    sealing: LessSafeKey,
    /// What the database keeps beside each secret to say which key sealed it:
    /// the first sixteen hex digits of the key's SHA-256. A restore under
    /// another key finds the secrets it cannot open by this.
    id: String,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Key").field("id", &self.id).finish()
    }
}

impl Key {
    /// A key from its 32 bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let unbound = UnboundKey::new(&AES_256_GCM, bytes)
            .map_err(|_| AppError::internal("second_step.key_unusable"))?;
        let id = hex::encode(Sha256::digest(bytes))[..16].to_string();
        Ok(Self {
            sealing: LessSafeKey::new(unbound),
            id,
        })
    }

    /// A key from a file holding its 32 bytes as 64 hex digits, the way
    /// `openssl rand -hex 32` writes them. A server whose product turns the
    /// second step on and has no key refuses to start, rather than letting
    /// people in with one step.
    pub fn from_file(path: &std::path::Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|err| {
            tracing::error!(error = %err, path = %path.display(), "the second step's key cannot be read");
            AppError::internal("second_step.no_key")
        })?;
        let bytes = hex::decode(text.trim())
            .ok()
            .filter(|bytes| bytes.len() == 32)
            .ok_or_else(|| {
                tracing::error!(path = %path.display(), "the second step's key is not 64 hex digits");
                AppError::internal("second_step.key_unusable")
            })?;
        Self::from_bytes(&bytes)
    }

    /// A fresh key, for a test or for an operator making the file.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        fill(&mut bytes);
        Self::from_bytes(&bytes).expect("thirty-two bytes are a key")
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// A secret sealed: a fresh nonce and the ciphertext with its tag, in
    /// base64. The nonce is random and 96 bits, which is safe for as many
    /// secrets as a workspace will ever have.
    ///
    /// Public so a module in the enterprise build can seal its own secret
    /// with this server's key (spec 098). The clear text never reaches a
    /// table, a takeout or the chain.
    pub fn seal(&self, secret: &[u8]) -> Result<String> {
        let mut nonce = [0u8; NONCE_LEN];
        fill(&mut nonce);
        let mut sealed = secret.to_vec();
        self.sealing
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut sealed,
            )
            .map_err(|_| AppError::internal("second_step.not_sealed"))?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&sealed);
        Ok(base64::engine::general_purpose::STANDARD.encode(out))
    }

    /// A secret this key sealed, opened; anything else is refused.
    pub fn open(&self, sealed: &str) -> Result<Vec<u8>> {
        let refused = || AppError::internal("second_step.not_opened");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(sealed)
            .map_err(|_| refused())?;
        if bytes.len() <= NONCE_LEN {
            return Err(refused());
        }
        let (nonce, rest) = bytes.split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| refused())?;
        let mut rest = rest.to_vec();
        let opened = self
            .sealing
            .open_in_place(nonce, Aad::empty(), &mut rest)
            .map_err(|_| refused())?;
        Ok(opened.to_vec())
    }
}

fn fill(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the operating system has a random source");
}

/// The thirty-second step an instant falls in.
pub fn step_of(at: DateTime<Utc>) -> i64 {
    at.timestamp().div_euclid(STEP_SECONDS)
}

/// The code an app shows for this secret in this step (RFC 4226's dynamic
/// truncation, six digits).
pub fn code_at(secret: &[u8], step: i64) -> u32 {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let mac = tag.as_ref();
    let offset = (mac[mac.len() - 1] & 0x0f) as usize;
    let number = u32::from_be_bytes([
        mac[offset] & 0x7f,
        mac[offset + 1],
        mac[offset + 2],
        mac[offset + 3],
    ]);
    number % 1_000_000
}

/// RFC 4648 base32, with no padding: how an `otpauth://` link carries a
/// secret.
pub fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// A sign-in that has taken its first step and waits for its second: the
/// token it holds, shown once, when it ends, and the screen to open.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    /// `auth.second-step`, or `auth.second-step-setup` for an account with no
    /// app yet.
    pub next: String,
}

/// What setting an app up shows: the link the QR code holds, and the QR code
/// drawn, as SVG.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub link: String,
    pub qr: String,
}

/// An account's app, as the table keeps it.
#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct App {
    sealed: String,
    key_id: String,
    confirmed: bool,
    last_step: Option<i64>,
}

async fn app_of(handle: &Handle, user: &str) -> Result<Option<App>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT sealed, key_id, confirmed_at != NONE AS confirmed, last_step
             FROM authenticator WHERE user = type::record('app_user', $user) LIMIT 1",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<App> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// Open the waiting sign-in for a person whose first step was right, with the
/// mark of somebody else who may have taken it.
pub(crate) async fn hold(
    handle: &Handle,
    user: &User,
    mark: Option<&identity::Mark>,
) -> Result<Held> {
    let next = match app_of(handle, &user.id).await? {
        // An app that is set up — under this key or, after a restore, under
        // another one — is asked for, never replaced here.
        Some(app) if app.confirmed => ENTER,
        _ => SET_UP,
    };
    let (token, expires_at) =
        identity::open_waiting(handle, user, Duration::minutes(WAIT_MINUTES), mark).await?;
    Ok(Held {
        token,
        expires_at,
        next: next.to_string(),
    })
}

/// The account behind a waiting sign-in, and the session's own id, or a
/// refusal that says the sign-in has ended.
async fn waiting(handle: &Handle, raw_token: &str) -> Result<(String, User)> {
    let ended = || AppError::unauthorized("identity.second_step_ended");
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(user) AS user FROM session
             WHERE token_hash = $hash AND kind = 'waiting' AND revoked_at IS NONE
                   AND expires_at > time::now()
             LIMIT 1",
        )
        .bind(("hash", identity::digest_of(raw_token)))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(ended)?;
    let session = row["id"].as_str().unwrap_or_default().to_string();
    let user = identity::get_by_id(handle, row["user"].as_str().unwrap_or_default())
        .await
        .map_err(|_| ended())?;
    if !user.state()?.may_sign_in() {
        return Err(ended());
    }
    Ok((session, user))
}

/// What setting an app up shows a waiting sign-in: a fresh secret, sealed and
/// kept with this sign-in until its first right code, as a link and a QR code.
/// Shown again with the same secret to the same sign-in, so a reload shows the
/// code already scanned; another sign-in of the account is shown its own
/// (spec 080). Refused to an account that has an app: only the operator's
/// command takes one away.
pub async fn setup(handle: &Handle, key: &Key, raw_token: &str, issuer: &str) -> Result<Setup> {
    let (session, user) = waiting(handle, raw_token).await?;
    let secret = pending(handle, key, &user, &session).await?;
    shown(issuer, &user, &secret)
}

/// A secret being set up, as the table keeps it beside its session.
#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct Pending {
    sealed: String,
    key_id: String,
}

async fn setup_of(handle: &Handle, session: &str) -> Result<Option<Pending>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT sealed, key_id FROM authenticator_setup
             WHERE session = type::record('session', $sid) LIMIT 1",
        )
        .bind(("sid", session.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Pending> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// The secret this session is setting an app up with: the one it was shown
/// before, or a fresh one kept with it. Refused to an account whose app is set
/// up.
///
/// It used to be the account's, shown to every sign-in of it until a first
/// right code: somebody with the password, in a window where no app was set
/// up yet, copied it, and the rightful person later scanned the same one
/// (a security audit, 2026-10-11).
async fn pending(handle: &Handle, key: &Key, user: &User, session: &str) -> Result<Vec<u8>> {
    if app_of(handle, &user.id)
        .await?
        .is_some_and(|app| app.confirmed)
    {
        return Err(AppError::forbidden("identity.second_step_set_up_already"));
    }
    let kept = |found: Option<Pending>| found.filter(|setup| setup.key_id == key.id());
    if let Some(setup) = kept(setup_of(handle, session).await?) {
        return key.open(&setup.sealed);
    }
    let mut secret = vec![0u8; SECRET_BYTES];
    fill(&mut secret);
    let written = handle
        .guarded(
            // This session's own, under another key, and the account's whose
            // sessions ended: none of them opens anything any more.
            "DELETE authenticator_setup WHERE user = type::record('app_user', $user)
                 AND (session = type::record('session', $sid) OR session.id = NONE
                      OR session.revoked_at != NONE OR session.expires_at <= time::now());
             CREATE authenticator_setup SET session = type::record('session', $sid),
                 user = type::record('app_user', $user), sealed = $sealed, key_id = $key_id;",
        )
        .bind("user", &user.id)
        .bind("sid", session)
        .bind("sealed", key.seal(&secret)?)
        .bind("key_id", key.id())
        .run()
        .await;
    match written {
        Ok(_) => Ok(secret),
        // The same screen asked twice at once: the one that was kept is the
        // secret, and both are shown it.
        Err(refused) => match kept(setup_of(handle, session).await?) {
            Some(setup) => key.open(&setup.sealed),
            None => Err(refused),
        },
    }
}

fn shown(issuer: &str, user: &User, secret: &[u8]) -> Result<Setup> {
    let link = link(issuer, &user.email, secret);
    let qr = String::from_utf8(crate::report::qr_svg(&link)?)
        .map_err(|_| AppError::internal("second_step.qr_not_drawn"))?;
    Ok(Setup { link, qr })
}

/// The `otpauth://` link an app takes: the issuer and the account in the
/// label and again as the issuer parameter, which is how Apple's Passwords
/// app and the others name the entry.
pub fn link(issuer: &str, account: &str, secret: &[u8]) -> String {
    let escape = |text: &str| -> String {
        text.bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'@' => {
                    (byte as char).to_string()
                }
                other => format!("%{other:02X}"),
            })
            .collect()
    };
    format!(
        "otpauth://totp/{issuer}:{account}?secret={secret}&issuer={issuer}&algorithm=SHA1&digits=6&period={period}",
        issuer = escape(issuer),
        account = escape(account),
        secret = base32(secret),
        period = STEP_SECONDS,
    )
}

/// Take the second step: a right code from the app turns the waiting sign-in
/// into a session. The app's first right code is also what keeps a new app.
///
/// A code is taken once: its step is written down, and a code of that step or
/// an earlier one is refused. A code one step either side of now is taken, for
/// a phone whose clock is a little off. A code is counted before it is
/// compared, and five end the sign-in: two hundred at once are cut at five
/// rather than all compared (spec 080).
///
/// The session is opened in the transaction that checks the waiting sign-in
/// is still open and ends it, so a new password, a reset or a revocation
/// landing while a code is on its way either ends the sign-in first and the
/// code opens nothing, or ends the session it opened with the others.
pub async fn finish(
    handle: &Handle,
    key: &Key,
    raw_token: &str,
    code: &str,
    now: DateTime<Utc>,
) -> Result<identity::Grant> {
    let (session, user) = waiting(handle, raw_token).await?;
    let tries = count_a_try(handle, &session).await?;
    if tries > WRONG_CODES {
        return Err(AppError::unauthorized("identity.second_step_ended"));
    }
    // The app that is set up, or the secret this sign-in is setting one up
    // with: never another sign-in's.
    let (secret, last_step, setting_up) = match app_of(handle, &user.id).await? {
        Some(app) if app.confirmed => (key.open(&app.sealed)?, app.last_step, None),
        _ => {
            let setup = setup_of(handle, &session)
                .await?
                .filter(|setup| setup.key_id == key.id())
                .ok_or_else(|| AppError::new("identity.second_step_not_set_up"))?;
            (key.open(&setup.sealed)?, None, Some(setup.sealed))
        }
    };
    let Some(step) = matching(&secret, last_step, code, now) else {
        if tries >= WRONG_CODES {
            end_session(handle, &session).await?;
            tracing::info!(
                user = user.id,
                "five wrong second-step codes ended a sign-in"
            );
            return Err(AppError::unauthorized("identity.second_step_ended"));
        }
        return Err(AppError::new("identity.wrong_second_step_code").on_field("code"));
    };
    let keep: &'static str = if setting_up.is_some() {
        // The first right code keeps this sign-in's secret as the account's
        // app, and every other secret being set up goes. Who else may have
        // taken the first step may hold the app: its id says so.
        concat!(
            identity::who_else_knows!(),
            "LET $setup = (SELECT * FROM ONLY authenticator_setup
                       WHERE session = type::record('session', $waiting) LIMIT 1);
         IF $setup = NONE OR $setup.sealed != $sealed {
             THROW '{\"code\":\"identity.second_step_not_set_up\"}'
         };
         IF array::len(SELECT VALUE id FROM authenticator
                       WHERE user = type::record('app_user', $user)) > 0 {
             THROW '{\"code\":\"identity.second_step_set_up_already\",\"status\":403}'
         };
         CREATE type::record('authenticator',
                 IF $mark = NONE { $fresh } ELSE { $mark + ':' + $fresh }) SET
             user = type::record('app_user', $user),
             sealed = $setup.sealed, key_id = $setup.key_id,
             confirmed_at = time::now(), last_step = $step;
         DELETE authenticator_setup WHERE user = type::record('app_user', $user);"
        )
    } else {
        // The step written down, and only if no other request took this step
        // first.
        "LET $app = (SELECT * FROM ONLY authenticator
                     WHERE user = type::record('app_user', $user) LIMIT 1);
         IF $app = NONE OR $app.confirmed_at = NONE OR ($app.last_step ?? -1) >= $step {
             THROW '{\"code\":\"identity.wrong_second_step_code\",\"field\":\"code\"}'
         };
         UPDATE type::record('authenticator', record::id($app.id)) SET last_step = $step;"
    };
    let opening = identity::Opening::person(handle, &user, true)?;
    let body = format!(
        "LET $w = (SELECT revoked_at, expires_at FROM ONLY type::record('session', $waiting));
         IF $w = NONE OR $w.revoked_at != NONE OR $w.expires_at <= time::now() {{
             THROW '{{\"code\":\"identity.second_step_ended\",\"status\":401}}'
         }};
         {keep}
         UPDATE type::record('session', $waiting) SET revoked_at = time::now();
         -- The first step's mistakes, and those a product counted against the
         -- account, go when the session opens (spec 080); a lock set while
         -- the code was on its way stays.
         UPDATE type::record('app_user', $user) SET failed_attempts = 0
             WHERE failed_attempts > 0 AND locked_until = NONE;
         {open}",
        open = identity::OPEN_SESSION,
    );
    opening
        .bind(handle.guarded(body))
        .bind("user", &user.id)
        .bind("step", step)
        .bind("waiting", &session)
        .bind("from", identity::made_in(&session))
        .bind("fresh", crate::ids::new_id())
        .bind("sealed", setting_up.unwrap_or_default())
        .run()
        .await?;
    Ok(opening.granted(&user))
}

/// One more code typed into this session, counted before it is compared, and
/// how many there have been (spec 080). Past the most the session is ended
/// here and nothing is compared.
async fn count_a_try(handle: &Handle, session: &str) -> Result<i64> {
    let mut committed = handle
        .guarded(
            "LET $s = type::record('session', $sid);
             UPDATE type::record('session', $sid) SET wrong_codes = (wrong_codes ?? 0) + 1;
             LET $tries = (SELECT VALUE wrong_codes FROM ONLY $s);
             IF $tries > $most {
                 UPDATE type::record('session', $sid) SET revoked_at = revoked_at ?? time::now()
             };
             RETURN $tries;",
        )
        .bind("sid", session)
        .bind("most", WRONG_CODES)
        .run()
        .await?;
    let tries: Option<i64> = committed.answer()?;
    Ok(tries.unwrap_or(0))
}

async fn end_session(handle: &Handle, session: &str) -> Result<()> {
    handle
        .guarded("UPDATE type::record('session', $sid) SET revoked_at = revoked_at ?? time::now()")
        .bind("sid", session)
        .run()
        .await?;
    Ok(())
}

/// Whether this six-digit code is the account's app's right now (spec 098).
///
/// Signing asks again, and a right code here is not the sign-in's code: it
/// is not remembered as `last_step`, so the next sign-in can still use the
/// step it was going to use. No app, or no key on this server, is a no
/// rather than an error.
pub async fn code_matches(
    handle: &Handle,
    user: &str,
    code: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let Some(key) = key() else {
        return Ok(false);
    };
    let Some(app) = app_of(handle, user).await? else {
        return Ok(false);
    };
    if !app.confirmed || app.key_id != key.id() {
        return Ok(false);
    }
    let secret = key.open(&app.sealed)?;
    Ok(matching(&secret, None, code, now).is_some())
}

/// The step a typed code is right for: one step either side of now, for a
/// phone whose clock is a little off, and never a step already taken.
fn matching(secret: &[u8], last: Option<i64>, code: &str, now: DateTime<Utc>) -> Option<i64> {
    let typed: u32 = Some(code.trim())
        .filter(|code| code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|code| code.parse().ok())?;
    let current = step_of(now);
    (current - 1..=current + 1)
        .filter(|step| last.is_none_or(|last| *step > last))
        .find(|step| code_at(secret, *step) == typed)
}

/// Whether a waiting sign-in is setting an app up rather than using one.
pub async fn is_setting_up(handle: &Handle, raw_token: &str) -> Result<bool> {
    let (_, user) = waiting(handle, raw_token).await?;
    Ok(!app_of(handle, &user.id)
        .await?
        .is_some_and(|app| app.confirmed))
}

/// The operator's command (`xlarge-server admin user reset-second-step`): the
/// person's app taken away and every session of theirs ended, on the owner's
/// word. Their next sign-in sets an app up. Answers whether there was one.
pub async fn reset(handle: &Handle, email: &str) -> Result<bool> {
    let user = identity::get_user(handle, email).await?;
    // The app going and the end of every session that already passed the
    // step are one transaction. A crash between the two would leave the app
    // gone and those sessions still signed in without it.
    let mut committed = handle
        .guarded(
            "LET $gone = (DELETE authenticator WHERE user = type::record('app_user', $user) RETURN BEFORE);
             UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $user) AND revoked_at IS NONE;
             RETURN $gone;",
        )
        .bind("user", user.id.clone())
        .run()
        .await?;
    let gone: Vec<serde_json::Value> = committed.answer()?;
    Ok(!gone.is_empty())
}

/// After a takeout is restored on this server: every app sealed under another
/// key is one nobody can use here, so it is taken away and its account sets
/// one up at its next sign-in. Answers how many (spec 031, question 2).
pub async fn after_restore(handle: &Handle, key: &Key) -> Result<usize> {
    let mut response = handle
        .conn()
        .query("DELETE authenticator WHERE key_id != $key_id RETURN BEFORE")
        .bind(("key_id", key.id().to_string()))
        .await
        .map_err(AppError::from)?;
    let gone: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if !gone.is_empty() {
        tracing::warn!(
            accounts = gone.len(),
            "restored under another key: these accounts set up their app again"
        );
    }
    Ok(gone.len())
}

/// Whether the account has an app that is set up. For the account screen and
/// a test; never what it is.
pub async fn has_app(handle: &Handle, user: &str) -> Result<bool> {
    Ok(app_of(handle, user).await?.is_some_and(|app| app.confirmed))
}

// ─────────── a person's own app and the owner's requirement (spec 035) ───────────

/// The owner's requirement, as their screen shows it.
#[derive(Debug, Clone, Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Requirement {
    pub required: bool,
    pub by: Option<String>,
    pub at: Option<DateTime<Utc>>,
    pub version: i64,
}

/// Whether the workspace requires the second step of all its people, and who
/// said so when. Not required until its owner says so.
pub async fn requirement(handle: &Handle) -> Result<Requirement> {
    let mut found = handle
        .conn()
        .query(
            "SELECT required, by, at, version
             FROM ONLY type::record('second_step_setting', 'the')",
        )
        .await
        .map_err(AppError::from)?;
    let row: Option<Requirement> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or(Requirement {
        required: false,
        by: None,
        at: None,
        version: 0,
    }))
}

/// Whether a person's right first step waits for a code from their app: the
/// product asks everybody, or this server keeps apps and the person has one or
/// their workspace requires one.
pub async fn is_asked_of(handle: &Handle, user: &str) -> Result<bool> {
    if for_everybody() {
        return Ok(true);
    }
    if key().is_none() {
        return Ok(false);
    }
    Ok(has_app(handle, user).await? || requirement(handle).await?.required)
}

/// A person's second step, as their account screen shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Own {
    /// Whether this server keeps apps at all.
    pub offered: bool,
    /// Whether the person's app is set up.
    pub on: bool,
    /// Whether everybody here is asked for it, so theirs stays on.
    pub required: bool,
}

pub async fn own(handle: &Handle, user: &str) -> Result<Own> {
    Ok(Own {
        offered: key().is_some(),
        on: has_app(handle, user).await?,
        required: for_everybody() || requirement(handle).await?.required,
    })
}

fn wrong_code() -> AppError {
    AppError::new("identity.wrong_second_step_code").on_field("appCode")
}

/// What setting their own app up shows a person who is signed in: a secret
/// kept with the session they are using until its first right code, as a link
/// and a QR code, the same one until then (spec 080). Refused to a person
/// whose app is set up, and on a server that keeps none.
pub async fn setup_own(handle: &Handle, user: &User, session: &str) -> Result<Setup> {
    let key = key().ok_or_else(no_key)?;
    let secret = pending(handle, key, user, session).await?;
    shown(&issuer(), user, &secret)
}

/// A person turns their app on: its first right code keeps it, their other
/// sessions end, and the one they are using counts as opened by the step.
pub async fn turn_on(
    handle: &Handle,
    user: &User,
    session: &str,
    code: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let key = key().ok_or_else(no_key)?;
    if app_of(handle, &user.id)
        .await?
        .is_some_and(|app| app.confirmed)
    {
        return Err(AppError::forbidden("identity.second_step_set_up_already"));
    }
    let setup = setup_of(handle, session)
        .await?
        .filter(|setup| setup.key_id == key.id())
        .ok_or_else(|| AppError::new("identity.second_step_not_set_up"))?;
    let secret = key.open(&setup.sealed)?;
    let step = matching(&secret, None, code, now).ok_or_else(wrong_code)?;
    // The app kept, every other secret being set up gone, the person's other
    // sessions ended and this one marked, in one write; and only for the
    // secret the code was checked against. Who else may be signed in here may
    // hold the app: its id says so.
    handle
        .guarded(concat!(
            identity::who_else_knows!(),
            "LET $setup = (SELECT * FROM ONLY authenticator_setup
                           WHERE session = type::record('session', $kept) LIMIT 1);
             IF $setup = NONE OR $setup.sealed != $sealed {
                 THROW '{\"code\":\"identity.second_step_not_set_up\"}'
             };
             IF array::len(SELECT VALUE id FROM authenticator
                           WHERE user = type::record('app_user', $user)) > 0 {
                 THROW '{\"code\":\"identity.second_step_set_up_already\",\"status\":403}'
             };
             CREATE type::record('authenticator',
                     IF $mark = NONE { $fresh } ELSE { $mark + ':' + $fresh }) SET
                 user = type::record('app_user', $user),
                 sealed = $setup.sealed, key_id = $setup.key_id,
                 confirmed_at = time::now(), last_step = $step;
             DELETE authenticator_setup WHERE user = type::record('app_user', $user);
             UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
                       AND id != type::record('session', $kept);
             UPDATE type::record('session', $kept)
                 SET stepped = true, proven_at = <datetime> $now;",
        ))
        .bind("user", &user.id)
        .bind("from", identity::made_in(session))
        .bind("fresh", crate::ids::new_id())
        .bind("sealed", &setup.sealed)
        .bind("step", step)
        .bind("kept", session)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    Ok(())
}

/// A person turns their app off with a current code from it, so a session
/// left open on a shared computer cannot take the step away from its owner.
/// Refused while everybody here is asked for it. Their other sessions end;
/// five wrong codes end the one they are typed into.
pub async fn turn_off(
    handle: &Handle,
    user: &User,
    session: &str,
    code: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    if for_everybody() || requirement(handle).await?.required {
        return Err(AppError::forbidden("identity.second_step_required_here"));
    }
    let key = key().ok_or_else(no_key)?;
    let app = app_of(handle, &user.id)
        .await?
        .filter(|app| app.confirmed)
        .ok_or_else(|| AppError::new("identity.second_step_not_set_up"))?;
    let secret = key.open(&app.sealed)?;
    // Counted before it is compared, as the sign-in's are (spec 080).
    let tries = count_a_try(handle, session).await?;
    if tries > WRONG_CODES {
        return Err(AppError::unauthorized(
            "identity.second_step_too_many_wrong",
        ));
    }
    let Some(step) = matching(&secret, app.last_step, code, now) else {
        if tries >= WRONG_CODES {
            end_session(handle, session).await?;
            tracing::info!(
                user = user.id,
                "five wrong codes to turn an app off ended the session"
            );
            return Err(AppError::unauthorized(
                "identity.second_step_too_many_wrong",
            ));
        }
        return Err(wrong_code());
    };
    // The app gone, the person's other sessions ended, and this one no longer
    // counted as opened by the step: should the owner have required it in
    // the same moment, it is refused at its next request (`authenticate`).
    handle
        .guarded(
            "LET $app = (SELECT * FROM ONLY authenticator
                         WHERE user = type::record('app_user', $user) LIMIT 1);
             IF $app = NONE OR ($app.last_step ?? -1) >= $step {
                 THROW '{\"code\":\"identity.wrong_second_step_code\",\"field\":\"appCode\"}'
             };
             DELETE type::record('authenticator', record::id($app.id));
             UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
                       AND id != type::record('session', $kept);
             -- The right code's try taken back: only wrong ones end it.
             UPDATE type::record('session', $kept) SET stepped = false,
                 proven_at = <datetime> $now,
                 wrong_codes = math::max([0, (wrong_codes ?? 1) - 1]);",
        )
        .bind("user", &user.id)
        .bind("step", step)
        .bind("kept", session)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    Ok(())
}

/// An owner resets another person's app, for a lost phone: it is removed and
/// the person's sessions end. Their own is refused, which is turning it off
/// with a code, or the operator's command for a phone that is gone. Answers
/// the person and whether they had one.
pub async fn reset_for(handle: &Handle, owner: &str, person: &str) -> Result<(User, bool)> {
    if owner == person {
        return Err(AppError::forbidden("identity.second_step_reset_own"));
    }
    let user = identity::get_by_id(handle, person).await?;
    let had = reset(handle, &user.email).await?;
    Ok((user, had))
}

/// The owner requires the second step of everybody in the workspace, or
/// lifts it. Refused on a server that keeps no app, and to an owner who has
/// not set up their own, who would be shut out by their own switch. Nobody's
/// session is ended here: a person's session the step did not open is
/// refused at its next request while it is required (`authenticate`).
pub async fn require(
    handle: &Handle,
    owner: &str,
    by: &str,
    required: bool,
    version: i64,
    now: DateTime<Utc>,
) -> Result<Requirement> {
    if key().is_none() {
        return Err(no_key());
    }
    if required && !has_app(handle, owner).await? {
        return Err(AppError::new("identity.second_step_own_first").on_field("required"));
    }
    handle
        .guarded(
            "LET $was = (SELECT VALUE version FROM ONLY type::record('second_step_setting', 'the')) ?? 0;
             IF $version != $was {
                 THROW '{\"code\":\"identity.second_step_stale\",\"field\":\"version\"}'
             };
             UPSERT type::record('second_step_setting', 'the') SET
                 required = $required, by = $by, at = <datetime> $now,
                 version = $was + 1;",
        )
        .bind("version", version)
        .bind("required", required)
        .bind("by", by)
        .bind("now", now)
        .run()
        .await?;
    requirement(handle).await
}

/// The mail a person is sent when an owner resets their app: which
/// workspace's owner, and when. No code and no link, so a mail that reached
/// somebody else opens nothing.
pub fn reset_mail(workspace: &str, at: DateTime<Utc>) -> (String, String) {
    let when = at.format("%Y-%m-%d %H:%M UTC").to_string();
    let params = [("workspace", workspace), ("when", when.as_str())];
    (
        crate::i18n::in_every_language("mail.second_step_reset.subject", &params)
            .replace("\n\n---\n\n", " / "),
        crate::i18n::in_every_language("mail.second_step_reset.body", &params),
    )
}
