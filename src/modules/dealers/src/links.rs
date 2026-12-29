//! A dealer's link to its Yerly business (spec 086): the invitation, the
//! claim that turns its code into a key, the key that names the caller at the
//! door, and revoking.
//!
//! Nothing secret is kept: the code and the key are shown once and stored as
//! their SHA-256, as the ids of rows of their own, so each is found by its id
//! and is one at most however many ask at once (docs/invariants.md 864, 856).
//! A pending link has no key (865), a revoked one loses it (862), and an
//! archived dealer's key names nobody (855).

use chrono::{DateTime, Duration, Utc};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;

use crate::cards;
use crate::model::{Caller, Claim, Claimed, Invitation};

/// How long an invitation's code is good for.
pub const CODE_HOURS: i64 = 72;

/// Crockford's base 32: no I, L, O or U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new code: ten characters of Crockford's base 32, fifty bits, in two
/// groups of five, drawn from the platform's 256-bit secret.
fn new_code() -> String {
    let (secret, _) = identity::new_link_secret();
    let bits = u64::from_str_radix(&secret[..13], 16).unwrap_or_default() & ((1 << 50) - 1);
    let mut code = String::with_capacity(11);
    for at in 0..10 {
        if at == 5 {
            code.push('-');
        }
        let shift = 45 - 5 * at;
        code.push(ALPHABET[((bits >> shift) & 31) as usize] as char);
    }
    code
}

/// A code as a person types it: capitals, no dashes or spaces, and the
/// letters Crockford reads as digits read as them.
fn plain_code(typed: &str) -> String {
    typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

fn code_digest(typed: &str) -> String {
    identity::digest_of(&format!("dealer-code:{}", plain_code(typed)))
}

/// Invite a dealer: a code good once for 72 hours, shown once. A pending
/// invitation's code is replaced; an active link refuses a new one (863), and
/// an archived dealer is invited by nobody.
pub async fn invite(ctx: &Ctx, dealer: &str, now: DateTime<Utc>) -> Result<Invitation> {
    let handle = ctx.handle();
    let card = cards::get(handle, dealer).await?;
    if !card.active {
        return Err(AppError::new("dealers.archived"));
    }
    let code = new_code();
    let until = now + Duration::hours(CODE_HOURS);
    handle
        .guarded(
            "LET $link = type::record('dealer_link', $dealer);
             IF $link.state = 'active' {
                 THROW '{\"code\":\"dealers.already_linked\"}'
             };
             DELETE dealer_code WHERE link = $link;
             IF record::exists($link) {
                 UPDATE $link SET state = 'pending', invited_by = type::record('app_user', $by),
                     invited_at = <datetime>$now, code_until = <datetime>$until,
                     business_id = NONE, business_name = NONE, claimed_at = NONE,
                     revoked_at = NONE, version = version + 1;
             } ELSE {
                 CREATE $link SET dealer = type::record('dealer', $dealer),
                     invited_by = type::record('app_user', $by),
                     invited_at = <datetime>$now, code_until = <datetime>$until;
             };
             CREATE type::record('dealer_code', $code) SET link = $link, until = <datetime>$until;",
        )
        .bind("dealer", &card.id)
        .bind("by", ctx.principal().user.clone())
        .bind("now", now)
        .bind("until", until)
        .bind("code", code_digest(&code))
        .run()
        .await?;
    Ok(Invitation {
        id: card.id,
        secret: code,
        until,
    })
}

/// A business id as Yerly sends it: a ULID or a UUID, kept as text.
fn a_business(id: &str) -> Result<String> {
    let id = id.trim().to_lowercase();
    let fits = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if fits {
        Ok(id)
    } else {
        Err(AppError::new("dealers.bad_business").on_field("business"))
    }
}

/// The claim (the machine's, at the door): the code spent, the link active
/// with its Yerly business, and a key for it answered once. A code nobody
/// issued, one spent, one past its day, one for an archived dealer, and a
/// business already linked here are refused; two claims of one code at once
/// both delete its row, so one goes again and finds it gone.
pub async fn claim(ctx: &Ctx, claim: Claim, now: DateTime<Utc>) -> Result<Claimed> {
    if !ctx.principal().is_system() {
        return Err(AppError::forbidden("dealers.door_only"));
    }
    let business = a_business(&claim.business_id)?;
    let name = claim
        .business_name
        .trim()
        .chars()
        .take(200)
        .collect::<String>();
    if name.is_empty() {
        return Err(AppError::new("dealers.bad_business").on_field("businessName"));
    }
    let (secret, _) = identity::new_link_secret();
    let key = format!("xld_{secret}");
    let code = code_digest(&claim.secret);
    // Which link the code is for, read first; the transaction asks again that
    // the code is still that link's, so a code spent in between is refused.
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE record::id(link) FROM type::record('dealer_code', $code)")
        .bind(("code", code.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    let link = found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("dealers.no_such_code"))?;
    ctx.handle()
        .guarded(
            "LET $c = type::record('dealer_code', $code);
             LET $l = type::record('dealer_link', $link);
             IF $c.link != $l { THROW '{\"code\":\"dealers.no_such_code\"}' };
             IF $c.until < <datetime>$now { THROW '{\"code\":\"dealers.code_expired\"}' };
             IF $l.state != 'pending' OR $l.dealer.active != true {
                 THROW '{\"code\":\"dealers.no_such_code\"}'
             };
             IF record::exists(type::record('dealer_business', $business)) {
                 THROW '{\"code\":\"dealers.business_linked\"}'
             };
             DELETE dealer_code WHERE link = $l;
             UPDATE type::record('dealer_link', $link) SET state = 'active',
                 business_id = $business, business_name = $name,
                 claimed_at = <datetime>$now, code_until = NONE, version = version + 1;
             CREATE type::record('dealer_key', $key) SET link = type::record('dealer_link', $link);
             CREATE type::record('dealer_business', $business)
                 SET link = type::record('dealer_link', $link);",
        )
        .bind("code", code)
        .bind("link", &link)
        .bind("now", now)
        .bind("business", business)
        .bind("name", name)
        .bind("key", identity::digest_of(&key))
        .run()
        .await?;
    Ok(Claimed {
        id: link,
        secret: key,
    })
}

/// End a link: its key and its business go at once (862), and a pending
/// code with them.
pub async fn revoke(ctx: &Ctx, dealer: &str, now: DateTime<Utc>) -> Result<()> {
    ctx.handle()
        .guarded(
            "LET $link = type::record('dealer_link', $dealer);
             IF !record::exists($link) OR $link.state = 'revoked' {
                 THROW '{\"code\":\"dealers.not_linked\"}'
             };
             DELETE dealer_key WHERE link = $link;
             DELETE dealer_business WHERE link = $link;
             DELETE dealer_code WHERE link = $link;
             UPDATE $link SET state = 'revoked', revoked_at = <datetime>$now,
                 code_until = NONE, version = version + 1;",
        )
        .bind("dealer", dealer)
        .bind("now", now)
        .run()
        .await?;
    Ok(())
}

/// Who a key names: its link, the dealer and the dealer's tier, while the
/// link is active and the dealer is not archived; nobody otherwise.
pub async fn caller(handle: &Handle, key: &str) -> Result<Option<Caller>> {
    let key = key.trim();
    if !key.starts_with("xld_") || key.len() > 100 {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(link) AS link, record::id(link.dealer) AS dealer,
                 link.dealer.tier AS tier
             FROM type::record('dealer_key', $key)
             WHERE link.state = 'active' AND link.dealer.active = true",
        )
        .bind(("key", identity::digest_of(key)))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Caller> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The caller a link is, while it is active and its dealer is not archived:
/// what an act at the door is for, read again on every act.
pub async fn of_link(handle: &Handle, link: &str) -> Result<Option<Caller>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS link, record::id(dealer) AS dealer, dealer.tier AS tier
             FROM type::record('dealer_link', $link)
             WHERE state = 'active' AND dealer.active = true",
        )
        .bind(("link", link.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Caller> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// When the link last called, kept to the minute or so: a call writes it
/// only when the last one is five minutes old, so a busy door is not a write
/// on every read.
pub async fn called(handle: &Handle, link: &str, now: DateTime<Utc>) -> Result<()> {
    let written = handle
        .conn()
        .query(
            "UPDATE type::record('dealer_link', $link) SET last_call_at = <datetime>$now
             WHERE last_call_at = NONE OR last_call_at < <datetime>$now - 5m",
        )
        .bind(("link", link.to_string()))
        .bind(("now", now))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from);
    match written {
        // Calls at once collide on the row; one of them wrote the minute,
        // which is all this is for. A dealer still reads where dealers are
        // read-only and the minute cannot be written.
        Err(err) if err.code == "db.conflict" || err.is_read_only() => Ok(()),
        other => other.map(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_ten_crockford_letters_in_two_groups() {
        let code = new_code();
        assert_eq!(code.len(), 11, "{code}");
        assert_eq!(&code[5..6], "-");
        assert!(
            code.chars()
                .filter(|c| *c != '-')
                .all(|c| ALPHABET.contains(&(c as u8))),
            "{code}"
        );
    }

    #[test]
    fn a_code_typed_loosely_is_the_same_code() {
        assert_eq!(code_digest("k7m2q-9xa4r"), code_digest("K7M2Q9XA4R"));
        assert_eq!(code_digest(" K7M2Q 9XA4R "), code_digest("K7M2Q-9XA4R"));
        assert_eq!(code_digest("O1234-IL567"), code_digest("01234-11567"));
    }
}
