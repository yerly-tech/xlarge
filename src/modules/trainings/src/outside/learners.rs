//! Outside learners: sign-up, the session secret, and the learner row.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, Code};

use super::quiz::name_of;
use super::{Learner, bare, email_of, secret_ok};

/// Sign up, or return the learner this e-mail already is. Never twice.
pub async fn sign_up(ctx: &Ctx, email: &str) -> Result<Learner> {
    sign_up_named(ctx, email, None).await
}

/// Sign up with the name the certificate prints. A learner who already has a
/// name keeps it; one who has none takes the name given here.
pub async fn sign_up_named(ctx: &Ctx, email: &str, name: Option<&str>) -> Result<Learner> {
    ctx.refuse_read_only("trainings", "trainings.outside")?;
    let email = email_of(email)?;
    let name = name.map(name_of).transpose()?;
    if let Some(found) = learner_by_email(ctx.handle(), &email).await? {
        if found.name.is_none()
            && let Some(name) = name
        {
            ctx.handle()
                .conn()
                .query("UPDATE type::record('course_learner', $id) SET name = $name")
                .bind(("id", bare(&found.id)))
                .bind(("name", name))
                .await
                .map_err(AppError::from)
                .and_then(|response| response.check().map_err(AppError::from))?;
            return learner_row(ctx.handle(), &found.id).await;
        }
        return Ok(found);
    }
    let id = xlarge_platform::ids::new_id();
    let created = ctx
        .handle()
        .conn()
        .query(
            "CREATE type::record('course_learner', $id) SET email = $email, name = $name ?? NONE",
        )
        .bind(("id", id))
        .bind(("email", email.clone()))
        .bind(("name", name))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map_err(AppError::from));
    if let Err(err) = created
        && err.code != "db.duplicate"
    {
        return Err(err);
    }
    learner_by_email(ctx.handle(), &email)
        .await?
        .ok_or_else(|| AppError::not_found("trainings.outside.no_learner").on_field("email"))
}

/// How many codes one address is mailed within `CODE_WINDOW`, whoever asks:
/// a stranger may type any address, and must not be able to mail it again
/// and again, nor stack its tries.
pub const CODES_PER_ADDRESS: i64 = 5;

/// The window `CODES_PER_ADDRESS` counts in, as SurrealDB writes a duration.
pub const CODE_WINDOW: &str = "1h";

/// Make the code that proves an address, for the caller to mail. A learner who
/// exists and one who does not yet are answered alike, and nothing else is made.
///
/// The new code ends the address's codes before it, so a guess is tried
/// against one live code, never against every one a stranger had mailed. An
/// address mailed `CODES_PER_ADDRESS` codes within `CODE_WINDOW` gets none,
/// and `None` tells the caller to mail nothing and answer as it always does.
pub async fn request_code(ctx: &Ctx, email: &str, name: Option<&str>) -> Result<Option<Code>> {
    ctx.refuse_read_only("trainings", "trainings.outside")?;
    let email = email_of(email)?;
    name.map(name_of).transpose()?;
    let email = address_of(ctx.handle(), email).await?;
    let code = identity::six_digits();
    let expires_at = chrono::Utc::now() + chrono::Duration::minutes(identity::CODE_MINUTES);
    // The count, the end of the codes before and the new code are one
    // transaction on the address's own row, so many callers asking at once
    // cannot pass the cap.
    let mut made = ctx
        .handle()
        .guarded(format!(
            "DELETE course_learner_mailed WHERE since <= time::now() - {CODE_WINDOW};
             LET $mails = (SELECT VALUE mails FROM type::record('course_learner_mailed', $address))[0] ?? 0;
             LET $allowed = $mails < $cap;
             IF $allowed {{
                 UPSERT type::record('course_learner_mailed', $address) SET mails = $mails + 1;
                 DELETE course_learner_code WHERE address = $address;
                 CREATE type::record('course_learner_code', $id) SET
                     address = $address, code_hash = $hash, expires_at = <datetime> $expires;
             }};
             RETURN $allowed;"
        ))
        .bind("id", xlarge_platform::ids::new_id())
        .bind("address", identity::pseudonym(ctx.handle(), &email).await?)
        .bind("hash", identity::digest_of(&code))
        .bind("expires", expires_at.to_rfc3339())
        .bind("cap", CODES_PER_ADDRESS)
        .run()
        .await?;
    let allowed: Option<bool> = made.answer()?;
    if !allowed.unwrap_or(false) {
        return Ok(None);
    }
    Ok(Some(Code {
        email,
        code,
        expires_at,
        user: None,
    }))
}

/// Spend a code: the learner it proves, signed up now if they are new, and
/// their session's secret. The session before ends here and not sooner.
///
/// Every live code of the address takes the guess in the transaction that
/// looks the code up, and one past its tries matches nothing, as on the
/// workspace's own door (spec 080).
///
/// The code that matched is deleted in that same transaction, so a spent code
/// leaves no row behind for anybody to grow the table with.
pub async fn prove(
    ctx: &Ctx,
    email: &str,
    code: &str,
    name: Option<&str>,
) -> Result<(Learner, String)> {
    ctx.refuse_read_only("trainings", "trainings.outside")?;
    let email = email_of(email)?;
    name.map(name_of).transpose()?;
    let email = address_of(ctx.handle(), email).await?;
    let mut committed = ctx
        .handle()
        .guarded(
            "UPDATE course_learner_code SET attempts += 1
                 WHERE address = $address AND expires_at > time::now();
             LET $found = (SELECT record::id(id) AS id, created_at FROM course_learner_code
                 WHERE address = $address AND expires_at > time::now()
                   AND code_hash = $hash AND attempts <= $limit
                 ORDER BY created_at DESC LIMIT 1);
             IF array::len($found) = 0 {
                 DELETE course_learner_code WHERE address = $address AND attempts >= $limit;
             } ELSE {
                 DELETE type::record('course_learner_code', $found[0].id);
             };
             RETURN $found[0].id;",
        )
        .bind("address", identity::pseudonym(ctx.handle(), &email).await?)
        .bind("hash", identity::digest_of(code.trim()))
        .bind("limit", identity::MAX_CODE_ATTEMPTS)
        .run()
        .await?;
    let spent: Option<String> = committed.answer()?;
    if spent.is_none() {
        return Err(wrong_code());
    }
    let learner = sign_up_named(ctx, &email, name).await?;
    // Somebody whose address folds to this one signed up in between.
    if learner.email != email {
        return Err(wrong_code());
    }
    let secret = issue_session(ctx, &learner.id).await?;
    Ok((learner, secret))
}

fn wrong_code() -> AppError {
    AppError::new("trainings.outside.wrong_code").on_field("oneTimeCode")
}

/// The address a code for this one goes to: the learner's own, when there is
/// one. Two addresses that fold to one key are one learner and can be two
/// mailboxes (a dotless i), and only the learner's own proves them.
async fn address_of(handle: &Handle, typed: String) -> Result<String> {
    Ok(learner_by_email(handle, &typed)
        .await?
        .map_or(typed, |learner| learner.email))
}

async fn learner_by_email(handle: &Handle, email: &str) -> Result<Option<Learner>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, email, name FROM course_learner
             WHERE email_key = fn::fold_key($email) LIMIT 1",
        )
        .bind(("email", email.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Learner> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// Open a session for this learner, replacing the one before it. The secret
/// is returned once, for the cookie. The row keeps the digest and the moment
/// the session stops, which is a signed-in session's length.
pub async fn issue_session(ctx: &Ctx, learner: &str) -> Result<String> {
    let learner = learner_row(ctx.handle(), learner).await?;
    let (secret, hash) = xlarge_platform::identity::new_link_secret();
    let expires =
        chrono::Utc::now() + chrono::Duration::days(xlarge_platform::identity::SESSION_DAYS);
    ctx.handle()
        .guarded(
            "UPSERT type::record('course_learner_session', $learner) SET
                 learner = type::record('course_learner', $learner),
                 secret_hash = $hash,
                 expires_at = <datetime> $expires;",
        )
        .bind("learner", &learner.id)
        .bind("hash", hash)
        .bind("expires", expires.to_rfc3339())
        .run()
        .await?;
    Ok(secret)
}

/// The learner this secret still names. An id, a wrong secret, and a session
/// whose time has passed are none.
pub async fn learner_id(handle: &Handle, secret: &str) -> Result<Option<String>> {
    if !secret_ok(secret) {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(learner) FROM course_learner_session
             WHERE secret_hash = $hash AND expires_at > time::now()
             LIMIT 1",
        )
        .bind(("hash", xlarge_platform::identity::digest_of(secret)))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(ids.into_iter().next())
}

pub(super) async fn learner_row(handle: &Handle, learner: &str) -> Result<Learner> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, email, name FROM ONLY type::record('course_learner', $id)")
        .bind(("id", bare(learner)))
        .await
        .map_err(AppError::from)?;
    let found: Option<Learner> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("trainings.outside.no_learner").on_field("learner"))
}
