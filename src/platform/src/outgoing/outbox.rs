use super::*;

/// Queue one mail. `None` when the same kind about the same thing was already
/// queued for this address: once is the rule, not an error.
pub async fn queue(ctx: &Ctx, mail: Outgoing) -> Result<Option<Mail>> {
    // Every mail leaves through this queue. A draft waits for a person to
    // send it, and leaves nothing yet.
    if !mail.draft {
        crate::gate::reached(crate::gate::Gate::Outgoing)?;
    }
    let address = mail.address.trim().to_string();
    if !an_address(&address) {
        return Err(AppError::new("field.not_an_email").on_field("address"));
    }
    if mail.subject.trim().is_empty() {
        return Err(AppError::new("field.required").on_field("subject"));
    }
    let once = digest(&format!(
        "{}|{}|{}",
        mail.kind,
        mail.about,
        folded(&address)
    ));
    let by = ctx.principal().user.clone();
    let company = company_for(ctx.handle(), &mail.about).await?;
    let response = ctx
        .handle()
        .conn()
        .query(format!(
            "CREATE type::record('mail', $id) SET
                 kind = $kind, about = $about, address = $address, once = $once,
                 subject = $subject, body = $body, files = $files,
                 state = $state, created_by = $by ?? NONE, for_whom = $for_whom ?? NONE,
                 company = type::record('company', $company)
             RETURN {FIELDS}"
        ))
        .bind(("id", crate::ids::new_id()))
        .bind(("company", company))
        .bind(("kind", mail.kind))
        .bind(("about", mail.about))
        .bind(("address", address))
        .bind(("once", once))
        .bind(("subject", mail.subject.trim().to_string()))
        .bind(("body", mail.body))
        .bind(("files", mail.files))
        .bind(("for_whom", mail.for_whom))
        .bind(("state", if mail.draft { "draft" } else { "waiting" }))
        .bind(("by", (!by.is_empty()).then_some(by)))
        .await;
    // A unique index refuses at either edge, as a notice's does (notify::raise).
    let taken = match response {
        Ok(mut response) => response.take(0).map_err(AppError::from),
        Err(err) => Err(AppError::from(err)),
    };
    match taken {
        Ok(row) => Ok(row),
        Err(err) if err.code == "db.duplicate" => Ok(None),
        Err(err) => Err(err),
    }
}

/// The company a new mail belongs to: the company of the
/// tagged record it is about, or else the one its sender is working in. A mail
/// queued by the machine about nothing tagged is the workspace's first
/// company's, `company:the`. Queuing is never refused for its company: the
/// module that queues has already decided the person may act on the record.
async fn company_for(handle: &Handle, about: &str) -> Result<String> {
    if let Some((table, id)) = about.split_once(':')
        && let Some(owner) = crate::company::of_record(handle, table, id).await?
    {
        return Ok(owner);
    }
    Ok(working_in(handle))
}

/// The company the request works in: its current one, else the first it
/// belongs to, else the workspace's first company (the machine's).
pub(super) fn working_in(handle: &Handle) -> String {
    let scope = handle.company_scope();
    scope
        .current
        .or_else(|| scope.companies.first().cloned())
        .unwrap_or_else(|| crate::identity::DEFAULT_COMPANY.to_string())
}

/// One mail by its id, when it is in a company this request sees. Another
/// company's mail is `mail.not_found`, the same answer as no mail at all.
pub async fn get(handle: &Handle, id: &str) -> Result<Mail> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('mail', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Mail> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("mail.not_found").with("id", id))
}
