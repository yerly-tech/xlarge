use chrono::{DateTime, Duration, Utc};
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::outgoing::{self, Outgoing};

use super::conversations::{messages_of, row};
use super::widget::word;
use super::{PROOF_WAIT, TRANSCRIPT_WAIT};

pub(super) fn address(conversation: &crate::model::Conversation) -> Result<&str> {
    conversation
        .email
        .as_deref()
        .ok_or_else(|| AppError::new("livechat.no_address").on_field("email"))
}

/// The transcript mailed to the address the visitor gave, once a minute. It
/// carries the words of both sides and nothing else.
pub async fn transcript(ctx: &Ctx, id: &str, now: DateTime<Utc>, language: &str) -> Result<bool> {
    let (conversation, channel) = row(ctx.handle(), id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    let address = address(&conversation)?.to_owned();
    if conversation
        .transcript_at
        .is_some_and(|at| now - at < Duration::seconds(TRANSCRIPT_WAIT))
    {
        return Err(AppError::new("livechat.too_fast").on_field("transcript"));
    }
    let messages = messages_of(ctx.handle(), &channel).await?;
    let mut body = String::new();
    for message in messages {
        let who = if message.from == "visitor" {
            word(language, "livechat.transcript.visitor")
        } else {
            word(language, "livechat.transcript.operator")
        };
        body.push_str(&format!("{who}: {}\n", message.text));
    }
    if body.is_empty() {
        body.push_str(&word(language, "livechat.transcript.empty"));
    }
    outgoing::queue(
        ctx,
        Outgoing {
            kind: "livechat_transcript".into(),
            about: format!(
                "livechat:{}:{}",
                conversation.id,
                now.timestamp().div_euclid(60)
            ),
            address,
            subject: word(language, "livechat.transcript.subject"),
            body,
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('livechat_conversation', $id)
                 SET transcript_at = <datetime> $now, version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("company", &conversation.company)
        .bind("id", conversation.id)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    Ok(true)
}

/// A visitor's ask for the transcript. The words go only to an
/// address its owner proved. Until then the address is mailed a fixed text
/// with a link, one a day whichever chat of this workspace asks, and the
/// words follow when the link is posted (`transcript_proved`). `base` is the
/// site's origin, which the link opens. `true` when the words were queued,
/// `false` when the link was.
pub async fn visitor_transcript(
    ctx: &Ctx,
    id: &str,
    now: DateTime<Utc>,
    language: &str,
    base: &str,
) -> Result<bool> {
    let (conversation, _channel) = row(ctx.handle(), id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    let address = address(&conversation)?.to_owned();
    if email_proved(ctx.handle(), id).await? {
        return transcript(ctx, id, now, language).await;
    }
    let base = base.trim().trim_end_matches('/');
    let origin = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"));
    if origin.is_none_or(|host| host.is_empty() || host.contains(['/', '?', '#', '@', ' '])) {
        return Err(AppError::new("livechat.not_sent"));
    }
    let (secret, kept) = xlarge_platform::identity::new_link_secret();
    let mailed_to = xlarge_platform::identity::digest_of(&address.trim().to_lowercase());
    let since = (now - Duration::seconds(PROOF_WAIT)).to_rfc3339();
    ctx.handle()
        .guarded(
            "DELETE livechat_proof_mailed WHERE at <= <datetime> $since;
             LET $last = (SELECT VALUE at FROM type::record('livechat_proof_mailed', [$company, $mailed_to]))[0];
             IF $last != NONE AND $last > <datetime> $since {
                 THROW '{\"code\":\"livechat.too_fast\"}';
             };
             UPSERT type::record('livechat_proof_mailed', [$company, $mailed_to]) SET
                 company = type::record('company', $company), at = <datetime> $now;
             UPDATE type::record('livechat_conversation', $id) SET
                 proof_kept = $kept, proof_at = <datetime> $now, version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("id", conversation.id.clone())
        .bind("company", &conversation.company)
        .bind("mailed_to", mailed_to)
        .bind("kept", kept)
        .bind("since", since)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    let link = format!("{base}/chat/transcript/confirm?t={secret}");
    outgoing::queue(
        ctx,
        Outgoing {
            kind: "livechat_proof".into(),
            about: format!("livechat-proof:{}:{}", conversation.id, now.timestamp()),
            address,
            subject: word(language, "livechat.proof.subject"),
            body: word(language, "livechat.proof.line").replace("{link}", &link),
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    Ok(false)
}

/// The link a visitor's address was mailed, posted within a day: the address
/// is proved for this chat, the link is spent, and the words are mailed.
pub async fn transcript_proved(
    ctx: &Ctx,
    token: &str,
    now: DateTime<Utc>,
    language: &str,
) -> Result<()> {
    let token = token.trim();
    if token.is_empty() {
        return Err(AppError::not_found("livechat.no_such_chat"));
    }
    let kept = xlarge_platform::identity::digest_of(token);
    let since = (now - Duration::seconds(PROOF_WAIT)).to_rfc3339();
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM livechat_conversation
             WHERE proof_kept = $kept AND proof_at > <datetime> $since {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("kept", kept.clone()))
        .bind(("since", since))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    let id = ids
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("livechat.no_such_chat"))?;
    let (conversation, _channel) = row(ctx.handle(), &id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    ctx.handle()
        .guarded(
            "LET $done = (UPDATE type::record('livechat_conversation', $id) SET
                 email_proved = true, proof_kept = NONE, version = version + 1
             WHERE proof_kept = $kept AND company = type::record('company', $company)
             RETURN VALUE record::id(id));
             IF array::len($done) = 0 {
                 THROW '{\"code\":\"livechat.no_such_chat\"}';
             };",
        )
        .bind("id", conversation.id.clone())
        .bind("company", &conversation.company)
        .bind("kept", kept)
        .run()
        .await?;
    transcript(ctx, &conversation.id, now, language).await?;
    Ok(())
}

/// Whether the owner of this chat's address posted the link it was mailed.
async fn email_proved(handle: &Handle, id: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE email_proved FROM ONLY type::record('livechat_conversation', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let proved: Option<bool> = found.take(0).map_err(AppError::from)?;
    Ok(proved == Some(true))
}
