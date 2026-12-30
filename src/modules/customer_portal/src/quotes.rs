//! A customer's quotes in the portal, and their decision on one (spec 018).
//!
//! The customer sees every quote of theirs that left draft (docs/invariants.md
//! 858) and decides a sent, valid one with the link and a code: six digits
//! mailed to the address they have on file and to no other — they cannot type
//! or change it — valid ten minutes and used once (859). Five wrong tries kill
//! the code and lock the link for a quarter of an hour, in which no new code is
//! sent (860, 861); a new code waits half a minute after the last (872) and a
//! link is sent at most three an hour, so the portal is neither a mail bomb nor
//! a guessing game (decided 2026-10-02). A
//! customer with no address sees the quote and is asked to call the
//! laboratory. The decision is the one the laboratory records; the chain keeps
//! the quote, the decision, the link and the address, never the code.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_sales::published::QuoteForCustomer;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::page::Listing;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

/// How long a code lives, how many tries it takes, how long a link is locked
/// after the last of them, how long between two codes, how many an hour.
pub const CODE_MINUTES: i64 = 10;
pub const TRIES: i64 = 5;
pub const LOCK_MINUTES: i64 = 15;
pub const COOLDOWN_SECONDS: i64 = 30;
pub const CODES_AN_HOUR: i64 = 3;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AboutQuote {
    #[serde(default, alias = "id")]
    pub quote: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deciding {
    #[serde(alias = "id")]
    pub quote: String,
    /// `accept` or `reject`.
    pub decision: String,
    pub one_time_code: String,
    /// Optional lines this customer adds before accepting. A rejection
    /// ignores them. Left out, nothing is added.
    #[serde(default)]
    pub add: Vec<String>,
}

/// One quote as the portal shows it, and whether this customer can decide it
/// here: sent, valid, and with an address on file for the code.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalQuote {
    #[serde(flatten)]
    pub quote: QuoteForCustomer,
    pub decidable: bool,
    pub instructions: Option<String>,
    /// Sent and valid, but nowhere to send a code: ask the laboratory.
    pub ask_the_laboratory: bool,
}

/// Where a code went, said so the customer recognises it and nobody else
/// learns it: `d***@example.com`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeSent {
    pub sent_to: String,
    pub minutes: i64,
}

/// A decision, as the chain keeps it: the quote as it now stands, the link
/// and the address the code went to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decided {
    #[serde(flatten)]
    pub quote: QuoteForCustomer,
    pub decision: String,
    pub link: String,
    pub email: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn customer(ctx: &Ctx) -> Result<String> {
    ctx.principal()
        .portal
        .clone()
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))
}

/// An address shown without being given away.
pub fn masked(email: &str) -> String {
    match email.split_once('@') {
        Some((name, domain)) => {
            let first: String = name.chars().take(1).collect();
            format!("{first}***@{domain}")
        }
        None => "***".into(),
    }
}

/// The customer's live link: the one their session came through, in the
/// company the session was opened for.
async fn live_link(ctx: &Ctx, partner: &str) -> Result<String> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM portal_link
             WHERE partner = type::record('partner', $partner) AND withdrawn_at = NONE
               AND expires_at > time::now() AND {READ_IN} ORDER BY id LIMIT 1"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let links: Vec<String> = response.take(0).map_err(AppError::from)?;
    links
        .into_iter()
        .next()
        .ok_or_else(|| AppError::forbidden("customer_portal.link_gone"))
}

async fn portal_quote(ctx: &Ctx, quote: QuoteForCustomer, partner: &str) -> Result<PortalQuote> {
    let on_file = xlarge_module_partners::published::email_of(ctx.handle(), partner)
        .await?
        .is_some();
    Ok(PortalQuote {
        instructions: None,
        decidable: quote.open && on_file,
        ask_the_laboratory: quote.open && !on_file,
        quote,
    })
}

/// This customer's quotes, newest first, as one page.
pub async fn quotes(ctx: &Ctx) -> Result<Listing<PortalQuote>> {
    let partner = customer(ctx)?;
    let today = ctx.today().to_string();
    let found =
        xlarge_module_sales::published::quotes_for_customer(ctx.handle(), &partner, &today).await?;
    let mut rows = Vec::with_capacity(found.len());
    for quote in found {
        rows.push(portal_quote(ctx, quote, &partner).await?);
    }
    Ok(Listing {
        rows,
        next_cursor: None,
    })
}

/// One of this customer's quotes; anybody else's is not found.
pub async fn quote(ctx: &Ctx, about: AboutQuote) -> Result<PortalQuote> {
    let partner = customer(ctx)?;
    let id = about
        .quote
        .ok_or_else(|| AppError::new("field.required").on_field("quote"))?;
    let found = xlarge_module_sales::published::quote_for_customer(
        ctx.handle(),
        &partner,
        &id,
        &ctx.today().to_string(),
    )
    .await?;
    let mut view = portal_quote(ctx, found, &partner).await?;
    if view.quote.state == "accepted" {
        view.instructions =
            xlarge_module_sales::published::quote_instructions(ctx, &id, &partner).await?;
    }
    Ok(view)
}

/// Make a code for deciding one quote and mail it to the address on file.
/// Answers where it went, masked, and — to the caller in this process only,
/// never over the wire — the code itself.
pub async fn request_code(ctx: &Ctx, about: AboutQuote) -> Result<(CodeSent, String)> {
    let partner = customer(ctx)?;
    let found = quote(ctx, about).await?;
    if !found.quote.open {
        return Err(AppError::new("customer_portal.quote_not_open").on_field("quote"));
    }
    let email = xlarge_module_partners::published::email_of(ctx.handle(), &partner)
        .await?
        .ok_or_else(|| AppError::new("customer_portal.ask_the_laboratory"))?;
    let link = live_link(ctx, &partner).await?;
    // The count and the insert are one transaction, and both requests write
    // the next sequence of this link. The unique index admits one. The other
    // is `db.duplicate` and runs again, and then sees the code just written
    // (invariant 872). A statement that only counted would let both through.
    let code = identity::six_digits();
    let code_id = xlarge_platform::ids::new_id();
    let locked = format!(
        "{{\"code\":\"customer_portal.code_locked\",\"field\":\"oneTimeCode\",\"params\":{{\"minutes\":\"{LOCK_MINUTES}\"}}}}"
    );
    let cooling = format!(
        "{{\"code\":\"customer_portal.code_cooldown\",\"params\":{{\"seconds\":\"{COOLDOWN_SECONDS}\"}}}}"
    );
    let too_many = format!(
        "{{\"code\":\"customer_portal.too_many_codes\",\"params\":{{\"count\":\"{CODES_AN_HOUR}\"}}}}"
    );
    for _ in 0..8 {
        let inserted = ctx
            .handle()
            .guarded(format!(
                "LET $link = type::record('portal_link', $link_id);
                 LET $locked = count(SELECT id FROM portal_code
                     WHERE link = $link AND locked_until != NONE
                       AND locked_until > time::now()) > 0;
                 IF $locked {{ THROW '{locked}' }};
                 LET $last = (SELECT VALUE requested_ns FROM portal_code
                     WHERE link = $link ORDER BY requested_ns DESC LIMIT 1);
                 IF array::len($last) > 0 AND $last[0] > time::nano(time::now() - <duration> $cooldown) {{
                     THROW '{cooling}'
                 }};
                 LET $in_hour = count(SELECT id FROM portal_code
                     WHERE link = $link AND requested_ns > time::nano(time::now() - 1h));
                 IF $in_hour >= $cap {{ THROW '{too_many}' }};
                 LET $max = (SELECT VALUE seq FROM portal_code_claim
                     WHERE link = $link ORDER BY seq DESC LIMIT 1);
                 LET $next = IF array::len($max) = 0 THEN 1 ELSE $max[0] + 1 END;
                 CREATE type::record('portal_code', $code_id) SET
                     link = $link, partner = type::record('partner', $partner),
                     quote = $quote, email = $email, code_hash = $hash,
                     expires_at = time::now() + <duration> $minutes;
                 CREATE portal_code_claim SET
                     link = $link, seq = $next, at_ns = time::nano(time::now()),
                     code = type::record('portal_code', $code_id);"
            ))
            .bind("link_id", link.clone())
            .bind("partner", partner.clone())
            .bind("quote", found.quote.id.clone())
            .bind("email", email.clone())
            .bind("hash", identity::digest_of(&code))
            .bind("code_id", code_id.clone())
            .bind("minutes", format!("{CODE_MINUTES}m"))
            .bind("cooldown", format!("{COOLDOWN_SECONDS}s"))
            .bind("cap", CODES_AN_HOUR)
            .run()
            .await;
        match inserted {
            Ok(_) => {
                return Ok((
                    CodeSent {
                        sent_to: masked(&email),
                        minutes: CODE_MINUTES,
                    },
                    code,
                ));
            }
            Err(err) if err.code == "db.duplicate" => continue,
            Err(err) => return Err(err),
        }
    }
    Err(AppError::busy("db.busy"))
}

/// Decide a quote with the code that was mailed for it.
pub async fn decide(ctx: &Ctx, input: Deciding) -> Result<Decided> {
    let partner = customer(ctx)?;
    let accept = match input.decision.trim() {
        "accept" => true,
        "reject" => false,
        _ => return Err(AppError::new("customer_portal.no_such_decision").on_field("decision")),
    };
    // The one-time code is spent before the quote is written: asked before both.
    ctx.refuse_read_only("sales", "customer_portal.decide_quote")?;
    let link = live_link(ctx, &partner).await?;
    let found = quote(
        ctx,
        AboutQuote {
            quote: Some(input.quote.clone()),
        },
    )
    .await?;
    if !found.quote.open {
        // A press whose own code this quote already spent is told the code is
        // spent, even after the first press closed the quote (859): a second
        // press of one code is not a press on a merely closed quote. Any
        // other code keeps the answer of the quote state.
        let spent: Option<bool> = ctx
            .handle()
            .conn()
            .query(
                "LET $link = type::record('portal_link', $link_id);
                 RETURN count(SELECT id FROM portal_code
                              WHERE link = $link AND quote = $quote
                                AND code_hash = $hash AND used_at != NONE) > 0;",
            )
            .bind(("link_id", link.clone()))
            .bind(("quote", found.quote.id.clone()))
            .bind(("hash", identity::digest_of(input.one_time_code.trim())))
            .await
            .map_err(AppError::from)?
            .take(1)
            .map_err(AppError::from)?;
        if spent.unwrap_or(false) {
            return Err(AppError::new("customer_portal.code_expired").on_field("oneTimeCode"));
        }
        return Err(AppError::new("customer_portal.quote_not_open").on_field("quote"));
    }

    #[derive(Deserialize, SurrealValue)]
    struct Waiting {
        id: String,
        email: String,
        code_hash: String,
        tries: i64,
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "LET $link = type::record('portal_link', $link_id);
             RETURN count(SELECT id FROM portal_code
                          WHERE link = $link AND locked_until != NONE
                            AND locked_until > time::now()) > 0;
             SELECT record::id(id) AS id, email, code_hash, tries
                 FROM portal_code
                 WHERE link = $link AND quote = $quote AND used_at = NONE
                   AND tries < $tries AND expires_at > time::now()
                 ORDER BY requested_at DESC LIMIT 1;",
        )
        .bind(("link_id", link.clone()))
        .bind(("quote", found.quote.id.clone()))
        .bind(("tries", TRIES))
        .await
        .map_err(AppError::from)?;
    let locked: Option<bool> = response.take(1).map_err(AppError::from)?;
    if locked.unwrap_or(false) {
        return Err(AppError::new("customer_portal.code_locked")
            .with("minutes", LOCK_MINUTES.to_string())
            .on_field("oneTimeCode"));
    }
    let waiting: Option<Waiting> = response.take(2).map_err(AppError::from)?;
    // None waiting: never asked for, used already, killed, or past its ten
    // minutes. One answer for all of them (859).
    let waiting = waiting
        .ok_or_else(|| AppError::new("customer_portal.code_expired").on_field("oneTimeCode"))?;
    if identity::digest_of(input.one_time_code.trim()) != waiting.code_hash {
        // Count in the database, and only while the counter is still the
        // number just read. Two wrong codes at once used to both write that
        // number, so the second one undid the first. A write that finds the
        // counter already moved reads it again. The fifth try locks (861).
        #[derive(Deserialize, SurrealValue)]
        struct Now {
            tries: i64,
            spent: bool,
        }
        let mut read = waiting.tries;
        let lock = format!("{LOCK_MINUTES}m");
        for _ in 0..TRIES {
            let updated = ctx
                .handle()
                .conn()
                .query(
                    "UPDATE type::record('portal_code', $id) SET tries = tries + 1,
                         locked_until = IF $read + 1 >= $max THEN time::now() + <duration> $lock
                                        ELSE NONE END
                     WHERE tries = $read AND tries < $max AND used_at = NONE
                     RETURN VALUE tries",
                )
                .bind(("id", waiting.id.clone()))
                .bind(("read", read))
                .bind(("max", TRIES))
                .bind(("lock", lock.clone()))
                .await
                .and_then(|response| response.check())
                .map_err(AppError::from);
            let moved = match updated {
                Err(err) if err.code == "db.conflict" => None,
                Err(err) => return Err(err),
                Ok(mut response) => match response.take::<Option<i64>>(0) {
                    Ok(value) => value,
                    Err(err) => {
                        let err = AppError::from(err);
                        if err.code == "db.conflict" {
                            None
                        } else {
                            return Err(err);
                        }
                    }
                },
            };
            if let Some(tries) = moved {
                if tries >= TRIES {
                    return Err(AppError::new("customer_portal.code_locked")
                        .with("minutes", LOCK_MINUTES.to_string())
                        .on_field("oneTimeCode"));
                }
                return Err(AppError::new("customer_portal.wrong_code")
                    .with("left", (TRIES - tries).to_string())
                    .on_field("oneTimeCode"));
            }
            let mut again = ctx
                .handle()
                .conn()
                .query(
                    "SELECT tries, used_at != NONE AS spent FROM type::record('portal_code', $id)",
                )
                .bind(("id", waiting.id.clone()))
                .await
                .map_err(AppError::from)?;
            let now: Option<Now> = again.take(0).map_err(AppError::from)?;
            let Some(now) = now else {
                return Err(AppError::new("customer_portal.code_expired").on_field("oneTimeCode"));
            };
            if now.spent {
                return Err(AppError::new("customer_portal.code_expired").on_field("oneTimeCode"));
            }
            if now.tries >= TRIES {
                return Err(AppError::new("customer_portal.code_locked")
                    .with("minutes", LOCK_MINUTES.to_string())
                    .on_field("oneTimeCode"));
            }
            read = now.tries;
        }
        return Err(AppError::new("customer_portal.code_locked")
            .with("minutes", LOCK_MINUTES.to_string())
            .on_field("oneTimeCode"));
    }
    // Spent before the decision, so a second press with the same code finds
    // nothing waiting; a refused decision leaves it spent, and the customer
    // asks for another. Two presses at once both read it waiting. Marking
    // `used_at` is not the guard: both of those writes have committed, and
    // the second press then reached the quote, which refused it with the
    // quote's own state (859). The press also inserts one `portal_code_use`
    // row for the code. The unique index admits one insert; the other is
    // the database's `db.duplicate`, answered as a spent code. A press that
    // finds the code already spent is told the same, by the database, and
    // inserts nothing. A collision is run again (`guarded`), and the second
    // time the code is already spent.
    ctx.handle()
        .guarded(
            "LET $code = type::record('portal_code', $id);
             LET $spent = (UPDATE $code SET used_at = time::now()
                 WHERE used_at = NONE RETURN VALUE id);
             IF array::len($spent) = 0 {
                 THROW '{\"code\":\"customer_portal.code_expired\",\"field\":\"oneTimeCode\"}'
             };
             CREATE type::record('portal_code_use', $claim) SET code = $code;",
        )
        .bind("id", waiting.id.clone())
        .bind("claim", xlarge_platform::ids::new_id())
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::new("customer_portal.code_expired").on_field("oneTimeCode")
            } else {
                err
            }
        })?;
    // The code is spent, and an acceptance can bring optional lines into the
    // total first. A rejection leaves them out. Adding one that is not
    // optional, or not this customer's, refuses the decision.
    if accept {
        for line in &input.add {
            xlarge_module_sales::published::include_for_customer(ctx, &partner, line).await?;
        }
    }
    let who = format!("portal: {}", waiting.email);
    let decided = xlarge_module_sales::published::decide_for_customer(
        ctx,
        &partner,
        &found.quote.id,
        accept,
        &who,
    )
    .await?;
    Ok(Decided {
        quote: decided,
        decision: if accept { "accept" } else { "reject" }.into(),
        link,
        email: waiting.email,
    })
}

/// Where a decision's code goes: the customer's own address when the
/// workspace's mail goes through a mail server, the operator's or its own,
/// sent in the background; otherwise nowhere, written to
/// the log only in a development build and only when a person at a terminal
/// asked for codes there (`XLARGE_CODE_TO_LOG`), as a sign-in code is.
async fn deliver(handle: &xlarge_platform::db::Handle, email: &str, code: &str) -> Result<()> {
    if let Some(through) = xlarge_platform::mail_server::through(handle).await? {
        let minutes = CODE_MINUTES.to_string();
        let params = [("code", code), ("minutes", minutes.as_str())];
        xlarge_platform::mail_server::send_later(
            through,
            email.to_string(),
            // From this module's own dictionary: the shell's has none of its
            // codes, and the code itself was what went out.
            xlarge_platform::i18n::in_every_language_from(
                crate::dictionary,
                "customer_portal.mail.code.subject",
                &[],
            )
            .replace("\n\n---\n\n", " / "),
            xlarge_platform::i18n::in_every_language_from(
                crate::dictionary,
                "customer_portal.mail.code.body",
                &params,
            ),
        );
        return Ok(());
    }
    #[cfg(debug_assertions)]
    if std::env::var_os("XLARGE_CODE_TO_LOG").is_some() {
        tracing::warn!(code, "portal decision code (development delivery)");
    }
    Ok(())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "customer_portal.quotes",
            permission: "customer_portal.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A customer's own quotes, newest first",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&quotes(&ctx).await?) }),
        },
        ActionDef {
            name: "customer_portal.quote",
            permission: "customer_portal.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One of a customer's own quotes, and whether it can be decided here",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let about: AboutQuote = read(input)?;
                    out(&quote(&ctx, about).await?)
                })
            },
        },
        ActionDef {
            name: "customer_portal.request_quote_code",
            permission: "customer_portal.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mail a code for deciding a quote to the customer's address on file",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let about: AboutQuote = read(input)?;
                    let partner = customer(&ctx)?;
                    let (sent, code) = request_code(&ctx, about).await?;
                    if let Some(email) =
                        xlarge_module_partners::published::email_of(ctx.handle(), &partner).await?
                    {
                        deliver(ctx.handle(), &email, &code).await?;
                    }
                    out(&sent)
                })
            },
        },
        ActionDef {
            name: "customer_portal.decide_quote",
            permission: "customer_portal.portal",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Accept or reject a quote with the code that was mailed for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Deciding = read(input)?;
                    out(&decide(&ctx, input).await?)
                })
            },
        },
    ]
}
