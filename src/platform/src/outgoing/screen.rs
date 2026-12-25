use super::outbox::working_in;
use super::worker::{replies, sender};
use super::*;

/// A page of the outbox, newest first: the Sent mail screen. Another
/// company's mail is not named.
pub async fn page(handle: &Handle, page: &crate::page::Page) -> Result<crate::page::Listing<Mail>> {
    let mut binds = Vec::new();
    crate::company::extend_binds(handle, &mut binds);
    crate::page::read(
        handle,
        crate::page::Source {
            table: "mail",
            fields: FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &[READ_IN],
        },
        page,
        binds,
        |mail: &Mail| crate::page::Cursor::by_id(mail.id.clone()),
    )
    .await
}

/// One mail as its screen shows it: the mail, and what may be done with it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    #[serde(flatten)]
    pub mail: Mail,
    /// Given up or held back, with an address still on it.
    pub may_send_again: bool,
    pub is_draft: bool,
}

pub async fn open(handle: &Handle, id: &str) -> Result<Opened> {
    let mail = get(handle, id).await?;
    Ok(Opened {
        may_send_again: matches!(mail.state.as_str(), "given_up" | "held")
            && mail.address.is_some(),
        is_draft: mail.state == "draft",
        mail,
    })
}

/// Send a mail given up or held back again, at the version read: tried from
/// the first again, now, and its address no longer held back — a manager
/// pressing this is a manager saying the address can receive.
pub async fn again(ctx: &Ctx, id: &str, version: i64) -> Result<Mail> {
    let mail = get(ctx.handle(), id).await?;
    if !matches!(mail.state.as_str(), "given_up" | "held") {
        return Err(AppError::new("mail.not_again").on_field("id"));
    }
    let Some(address) = mail.address.clone() else {
        return Err(AppError::new("mail.no_address").on_field("id"));
    };
    ctx.handle()
        .guarded(
            "DELETE type::record('mail_held', $held);
             LET $moved = (UPDATE type::record('mail', $id) SET state = 'waiting',
                 attempts = 0, last_error = NONE, next_at = time::now(), version += 1
             WHERE version = $version AND state IN ['given_up', 'held'] RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"mail.stale\",\"field\":\"version\"}' };",
        )
        .bind("held", digest(&folded(&address)))
        .bind("id", id)
        .bind("version", version)
        .run()
        .await?;
    get(ctx.handle(), id).await
}

/// A draft corrected by a person before it goes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Correcting {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default, rename = "title")]
    pub subject: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
}

/// Correct a draft's address, subject or words, at the version read; a box
/// left empty keeps what was there. A draft sent to another address takes that
/// address's place in the rule of once: the same mail already queued for it is
/// refused.
pub async fn correct(ctx: &Ctx, input: Correcting) -> Result<Mail> {
    let given = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
    let input = Correcting {
        address: given(input.address),
        subject: given(input.subject),
        body: given(input.body),
        ..input
    };
    let mail = get(ctx.handle(), &input.id).await?;
    if mail.state != "draft" {
        return Err(AppError::new("mail.not_a_draft").on_field("id"));
    }
    let address = input
        .address
        .map(|address| address.trim().to_string())
        .or(mail.address.clone())
        .unwrap_or_default();
    if !an_address(&address) {
        return Err(AppError::new("field.not_an_email").on_field("address"));
    }
    let subject = input
        .subject
        .map(|subject| subject.trim().to_string())
        .unwrap_or(mail.subject.clone());
    if subject.is_empty() {
        return Err(AppError::new("field.required").on_field("subject"));
    }
    let body = input.body.unwrap_or(mail.body.clone());
    let once = digest(&format!(
        "{}|{}|{}",
        mail.kind,
        mail.about,
        folded(&address)
    ));
    let written = ctx
        .handle()
        .guarded(
            "LET $moved = (UPDATE type::record('mail', $id) SET address = $address,
                 subject = $subject, body = $body, once = $once, version += 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"mail.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", input.id.as_str())
        .bind("address", address.as_str())
        .bind("subject", subject.as_str())
        .bind("body", body.as_str())
        .bind("once", once.as_str())
        .bind("version", input.version)
        .run()
        .await;
    match written {
        Ok(_) => get(ctx.handle(), &input.id).await,
        Err(err) if err.code == "db.duplicate" => {
            Err(AppError::new("mail.already_queued").on_field("address"))
        }
        Err(err) => Err(err),
    }
}

/// Send a draft as it is now, at the version read.
pub async fn send_draft(ctx: &Ctx, id: &str, version: i64) -> Result<Mail> {
    let mail = get(ctx.handle(), id).await?;
    if mail.state != "draft" {
        return Err(AppError::new("mail.not_a_draft").on_field("id"));
    }
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('mail', $id) SET state = 'waiting',
                 next_at = time::now(), version += 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"mail.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", id)
        .bind("version", version)
        .run()
        .await?;
    get(ctx.handle(), id).await
}

/// Where a workspace's mail stands, for the top of the Sent mail screen: this
/// hour's and this month's, against their limits where there are limits, and
/// where answers go.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub hour: String,
    pub month: String,
    pub reply_to: Option<String>,
}

pub async fn shown(ctx: &Ctx, limits: Limits) -> Result<Shown> {
    let standing = standing(ctx.handle(), limits, Utc::now()).await?;
    let against = |count: i64, cap: Option<i64>| match cap {
        Some(cap) => format!("{count} / {cap}"),
        None => count.to_string(),
    };
    Ok(Shown {
        hour: against(standing.this_hour, standing.per_hour),
        month: against(standing.this_month, standing.per_month),
        reply_to: reply_to_of(ctx, &working_in(ctx.handle())).await?,
    })
}

/// Where answers to one company's mail go.
async fn reply_to_of(ctx: &Ctx, company: &str) -> Result<Option<String>> {
    let earlier = sender(ctx).await?.1;
    Ok(replies(ctx.handle(), earlier).await?.remove(company))
}

/// Say where answers to one company's mail go; nothing, and none.
/// The company named, or the one the request works in; a person
/// sets only a company they belong to, so a manager of one company never
/// takes another's answers.
pub async fn set_reply_to(
    ctx: &Ctx,
    address: Option<String>,
    company: Option<String>,
) -> Result<Option<String>> {
    let address = address
        .map(|address| address.trim().to_string())
        .filter(|address| !address.is_empty());
    if let Some(address) = address.as_deref()
        && !an_address(address)
    {
        return Err(AppError::new("field.not_an_email").on_field("address"));
    }
    let current = working_in(ctx.handle());
    let company = crate::company::write_company(
        ctx.handle(),
        Some(
            company
                .as_deref()
                .map(str::trim)
                .filter(|named| !named.is_empty())
                .unwrap_or(&current),
        ),
    )?;
    let mut written = ctx
        .handle()
        .guarded(
            "UPDATE type::record('company', $company) SET reply_to = $address ?? NONE,
                 version += 1 RETURN VALUE record::id(id);",
        )
        .bind("company", company.as_str())
        .bind("address", address.clone())
        .run()
        .await?;
    let written: Vec<String> = written.take(0)?;
    if written.is_empty() {
        return Err(AppError::not_found("identity.no_such_company").with("company", company));
    }
    // The workspace's address from before was the first company's: said
    // again, it gives way to the company's own.
    if company == crate::identity::DEFAULT_COMPANY {
        ctx.platform()
            .await?
            .guarded(
                "UPDATE type::record('tenant', $key) SET reply_to = NONE, version += 1
                 WHERE reply_to != NONE;",
            )
            .bind("key", ctx.tenant().as_str())
            .run()
            .await?;
    }
    Ok(address)
}
