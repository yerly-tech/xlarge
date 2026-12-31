use super::limits::{
    Count, day_key, give_back, hour_key, month_key, next_day, next_hour, next_month, take_one,
};
use super::*;

/// What one pass did.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Drained {
    pub sent: usize,
    pub later: usize,
    pub held: usize,
    pub given_up: usize,
    /// Waiting for the next hour, month or day.
    pub over_a_limit: usize,
    /// Claimed by another worker first.
    pub taken_by_another: usize,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Due {
    id: String,
    version: i64,
    /// The company it belongs to (`mail.company`), whose Reply-To it carries.
    company: String,
}

/// The name a workspace's mail comes from, and where answers to its first
/// company's mail went before each company said its own (`tenant.reply_to`).
pub(crate) async fn sender(ctx: &Ctx) -> Result<(String, Option<String>)> {
    let platform = ctx.platform().await?;
    let mut response = platform
        .conn()
        .query("SELECT name, reply_to FROM ONLY type::record('tenant', $key)")
        .bind(("key", ctx.tenant().as_str().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let row = row.unwrap_or_default();
    let name = row["name"]
        .as_str()
        .unwrap_or(ctx.tenant().as_str())
        .to_string();
    let reply_to = row["reply_to"].as_str().map(str::to_string);
    let signed = std::env::var(SIGNED_AS)
        .ok()
        .map(|product| product.trim().to_string())
        .filter(|product| !product.is_empty());
    Ok((
        signed.map_or_else(|| name.clone(), |product| format!("{name} · {product}")),
        reply_to,
    ))
}

/// Send what is due in this workspace (spec 076): the job `mail.send`.
pub async fn drain(ctx: &Ctx, post: &Post, limits: Limits) -> Result<Drained> {
    let handle = ctx.handle();
    let mut done = Drained::default();
    // A worker that stopped between claiming and answering left its mail
    // claimed: it waits again, at a new version.
    handle
        .guarded(format!(
            "UPDATE mail SET state = 'waiting', claimed_at = NONE, version += 1
             WHERE state = 'sending' AND claimed_at < time::now() - {CLAIM_MINUTES}m;"
        ))
        .run()
        .await?;
    forget(handle).await?;

    // `mail_due` is `(state, next_ns)`. `next_ns` is nanoseconds, so the range
    // is time order; a datetime index is not (ADR 0043).
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, version,
                 record::id(company ?? type::record('company', 'the')) AS company
             FROM mail
             WHERE state = 'waiting' AND next_ns <= time::nano()
             ORDER BY next_at
             LIMIT {PER_PASS}"
        ))
        .await
        .map_err(AppError::from)?;
    let due: Vec<Due> = response.take(0).map_err(AppError::from)?;
    if due.is_empty() {
        return Ok(done);
    }
    let (from_name, earlier) = sender(ctx).await?;
    let replies = replies(handle, earlier).await?;
    let platform = ctx.platform().await?;
    // The operator's mail server comes first; without one, the workspace's
    // own, when its owner entered one (spec 076).
    let own = match post {
        Post::Server => crate::mail_server::in_use(handle).await?,
        Post::StandIn(_) => None,
    };

    for one in due {
        // Claimed at the version read, in one statement: of eight workers
        // reading the same row, one moves it on and the rest find nothing.
        let mut claimed = handle
            .guarded(format!(
                "UPDATE type::record('mail', $id) SET state = 'sending',
                     claimed_at = time::now(), version += 1
                 WHERE state = 'waiting' AND version = $version
                 RETURN {FIELDS};"
            ))
            .bind("id", one.id.as_str())
            .bind("version", one.version)
            .run()
            .await?;
        let claimed: Vec<Mail> = claimed.take(0)?;
        let Some(mail) = claimed.into_iter().next() else {
            done.taken_by_another += 1;
            continue;
        };
        let now = Utc::now();
        let Some(address) = mail.address.clone() else {
            settle(handle, &mail, "given_up", None, Some("mail.no_address"), 0).await?;
            done.given_up += 1;
            continue;
        };

        // Held back: the address said for good that it cannot receive.
        let held = digest(&folded(&address));
        let mut found = handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM type::record('mail_held', $held)")
            .bind(("held", held.clone()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = found.take(0).map_err(AppError::from)?;
        if !found.is_empty() {
            settle(handle, &mail, "held", None, Some("mail.held"), 0).await?;
            done.held += 1;
            continue;
        }

        // The limits: the server's day, the workspace's month and hour.
        let mut taken: Vec<(Handle, Count, String)> = Vec::new();
        let mut wait_until = None;
        if let Some(cap) = limits.per_day {
            if take_one(&platform, Count::Server, &day_key(now), cap).await? {
                taken.push((platform.clone(), Count::Server, day_key(now)));
            } else {
                wait_until = Some(next_day(now));
            }
        }
        // The hour and the month are counted with or without a limit, so the
        // Sent mail screen says what went; past a limit the mail waits.
        if wait_until.is_none() {
            let cap = limits.per_month.unwrap_or(i64::MAX);
            if take_one(handle, Count::Workspace, &month_key(now), cap).await? {
                taken.push((handle.clone(), Count::Workspace, month_key(now)));
            } else {
                wait_until = Some(next_month(now));
                crate::notify::raise(
                    handle,
                    crate::notify::Message::to(
                        crate::notify::To::Role(crate::identity::Role::Owner),
                        "mail.alert.month_full",
                    )
                    .at(crate::notify::Level::Warning)
                    .with(serde_json::json!({ "limit": cap.to_string() }))
                    .pointing_at("screen:mail.list")
                    .once_about("mail.month_full", month_key(now)),
                )
                .await?;
            }
        }
        if wait_until.is_none() {
            let cap = limits.per_hour.unwrap_or(i64::MAX);
            if take_one(handle, Count::Workspace, &hour_key(now), cap).await? {
                taken.push((handle.clone(), Count::Workspace, hour_key(now)));
            } else {
                wait_until = Some(next_hour(now));
            }
        }
        if let Some(until) = wait_until {
            for (on, count, key) in &taken {
                give_back(on, *count, key).await?;
            }
            wait(handle, &mail, until).await?;
            done.over_a_limit += 1;
            continue;
        }

        // A file that cannot be read or made now is a mail that waits, as
        // one the mail server put off does: nothing goes without its file.
        let answer = match enclosed(ctx, &mail.files).await {
            Ok(files) => {
                let letter = Letter {
                    from_name: from_name.clone(),
                    reply_to: replies.get(&one.company).cloned(),
                    to: address.clone(),
                    subject: mail.subject.clone(),
                    body: mail.body.clone(),
                    files,
                };
                post.hand(own.as_ref(), &letter).await
            }
            Err(err) => {
                tracing::warn!(code = err.code, "a file a mail carries was not ready");
                Answer::Later(err.code)
            }
        };
        match answer {
            Answer::Taken => {
                settle(handle, &mail, "sent", None, None, 1).await?;
                done.sent += 1;
            }
            Answer::Later(why) => {
                for (on, count, key) in &taken {
                    give_back(on, *count, key).await?;
                }
                let attempts = mail.attempts + 1;
                if attempts >= ATTEMPTS {
                    settle(handle, &mail, "given_up", None, Some(&why), 1).await?;
                    tell_the_owner(handle, &mail).await?;
                    done.given_up += 1;
                } else {
                    let step = usize::try_from(attempts - 1)
                        .unwrap_or(0)
                        .min(LADDER.len() - 1);
                    let next = now + Duration::seconds(LADDER[step]);
                    settle(handle, &mail, "waiting", Some(next), Some(&why), 1).await?;
                    done.later += 1;
                }
            }
            Answer::Never { recipient, why } => {
                if recipient {
                    handle
                        .guarded(
                            "UPSERT type::record('mail_held', $held) SET address = $address,
                                 why = $why, held_at = time::now();",
                        )
                        .bind("held", held.as_str())
                        .bind("address", address.as_str())
                        .bind("why", why.as_str())
                        .run()
                        .await?;
                    settle(handle, &mail, "held", None, Some(&why), 1).await?;
                    done.held += 1;
                } else {
                    settle(handle, &mail, "given_up", None, Some(&why), 1).await?;
                    tell_the_owner(handle, &mail).await?;
                    done.given_up += 1;
                }
            }
        }
    }
    Ok(done)
}

/// Where answers go, by company: each company's own (`company.reply_to`), and
/// for the first company, until it says its own, the workspace's from before.
pub(super) async fn replies(
    handle: &Handle,
    earlier: Option<String>,
) -> Result<std::collections::HashMap<String, String>> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, reply_to FROM company WHERE reply_to != NONE")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mut replies: std::collections::HashMap<String, String> = rows
        .into_iter()
        .filter_map(|row| {
            Some((
                row["id"].as_str()?.to_string(),
                row["reply_to"].as_str()?.to_string(),
            ))
        })
        .collect();
    if let Some(earlier) = earlier {
        replies
            .entry(crate::identity::DEFAULT_COMPANY.to_string())
            .or_insert(earlier);
    }
    Ok(replies)
}

/// The files a mail carries, read from this workspace's store.
async fn enclosed(ctx: &Ctx, files: &[String]) -> Result<Vec<Enclosed>> {
    let mut out = Vec::with_capacity(files.len());
    for id in files {
        if let Some(made) = id.strip_prefix(MADE) {
            let mut parts = made.splitn(3, '|');
            let (Some(surface), Some(about), Some(language)) =
                (parts.next(), parts.next(), parts.next())
            else {
                return Err(AppError::internal("mail.file_not_made"));
            };
            let maker = MAKER
                .get()
                .ok_or_else(|| AppError::internal("mail.file_not_made"))?;
            let what =
                crate::shared::Shared::new(ctx.tenant(), surface, about, language, Utc::now());
            out.push(maker(ctx.clone(), what).await?);
            continue;
        }
        let (attachment, bytes) = crate::files::read(ctx.handle(), ctx.files(), id).await?;
        out.push(Enclosed {
            name: attachment.name.clone(),
            content_type: attachment.content_type.clone(),
            bytes,
        });
    }
    Ok(out)
}

/// Move a claimed mail on, at the version it was claimed at.
async fn settle(
    handle: &Handle,
    mail: &Mail,
    state: &str,
    next_at: Option<DateTime<Utc>>,
    why: Option<&str>,
    tried: i64,
) -> Result<()> {
    // At the version the claim left it: a row moved meanwhile is refused as
    // stale rather than answered as written (spec 072).
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('mail', $id) SET state = $state,
                 attempts += $tried, last_error = $why ?? NONE, claimed_at = NONE,
                 next_at = IF $next THEN <datetime> $next ELSE next_at END,
                 sent_at = IF $state = 'sent' THEN time::now() ELSE sent_at END,
                 version += 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"mail.stale\"}' };",
        )
        .bind("id", mail.id.as_str())
        .bind("state", state)
        .bind("tried", tried)
        .bind("why", why.map(str::to_string))
        .bind("next", next_at.map(|at| at.to_rfc3339()))
        .bind("version", mail.version)
        .run()
        .await?;
    Ok(())
}

/// Put a claimed mail back to wait for a limit's next window, no try spent.
async fn wait(handle: &Handle, mail: &Mail, until: DateTime<Utc>) -> Result<()> {
    settle(
        handle,
        mail,
        "waiting",
        Some(until),
        Some("mail.over_a_limit"),
        0,
    )
    .await
}

/// The owner in the mail's company, told once about a mail given up.
async fn tell_the_owner(handle: &Handle, mail: &Mail) -> Result<()> {
    crate::notify::raise(
        handle,
        crate::notify::Message::to(
            crate::notify::To::Role(crate::identity::Role::Owner),
            "mail.alert.given_up",
        )
        .at(crate::notify::Level::Warning)
        .with(serde_json::json!({ "subject": mail.subject }))
        .pointing_at("screen:mail.list")
        .in_company(mail.company.clone())
        .once_about("mail.given_up", mail.id.clone()),
    )
    .await?;
    Ok(())
}
