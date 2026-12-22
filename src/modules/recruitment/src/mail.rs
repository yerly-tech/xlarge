//! An opening's mail address (spec 178). A message to it, through the
//! platform's incoming mail, becomes an applicant and the file on it is
//! their CV. A reply written on the applicant is sent back to that sender.
//! Closing the opening takes the address away.

use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::incoming::{self, IncomingFile, OpeningMail};
use xlarge_platform::outgoing::{self, Outgoing};

use crate::hiring;
use crate::model::{ApplicantShown, Replying};

fn say(code: &str, params: &[(&str, &str)]) -> String {
    xlarge_platform::i18n::say_from(crate::dictionary, "en", code, params)
}

/// The address people write to: the opening's local part, at the workspace
/// mailbox's domain when one is kept, and the local part alone until then.
pub async fn address_for(handle: &Handle, local: &str) -> Result<String> {
    let shown = incoming::shown(handle).await?;
    let domain = shown
        .mailbox
        .as_ref()
        .and_then(|mailbox| mailbox.account.split('@').nth(1))
        .map(str::trim)
        .filter(|domain| !domain.is_empty());
    Ok(match domain {
        Some(domain) => format!("{local}@{domain}"),
        None => local.to_string(),
    })
}

/// File the opening's address, so a mail to it lands here. The local part
/// is the opening's number, already written on the row.
pub async fn publish_alias(ctx: &Ctx, opening_id: &str) -> Result<()> {
    let row = hiring::opening_row(ctx.handle(), opening_id).await?;
    let local = row
        .alias
        .filter(|local| !local.is_empty())
        .ok_or_else(|| AppError::new("recruitment.not_created"))?;
    incoming::set_alias(
        ctx.handle(),
        incoming::AliasSetting {
            local,
            target: "opening".into(),
            record: Some(row.id),
        },
    )
    .await?;
    Ok(())
}

/// Stop filing mail to an opening. Missing is nothing to do: it was already
/// taken away, or the opening never had one.
pub async fn withdraw_alias(handle: &Handle, opening_id: &str) -> Result<()> {
    let row = hiring::opening_row(handle, opening_id).await?;
    let Some(local) = row.alias.filter(|local| !local.is_empty()) else {
        return Ok(());
    };
    match incoming::remove_alias(handle, &local).await {
        Ok(()) => Ok(()),
        Err(err) if err.code == "mail.alias_no_such" => Ok(()),
        Err(err) => Err(err),
    }
}

/// A mail to an open opening becomes an applicant. The first CV-shaped file
/// is their CV; any other file is kept with them. The body is the note.
pub async fn land(ctx: &Ctx, mail: OpeningMail) -> Result<String> {
    let handle = ctx.handle();
    let opening = hiring::opening_row(handle, &mail.opening).await?;
    company::write_company(handle, Some(&opening.company))?;
    if opening.state != "open" {
        return Err(AppError::new("recruitment.opening_closed").on_field("opening"));
    }
    let email = mail.arrived.from_address.trim();
    // Ask the applicant field's own predicate before storing any files.
    let mut check = handle
        .conn()
        .query("RETURN string::len($email) <= 254 AND string::is_email($email)")
        .bind(("email", email.to_string()))
        .await?;
    let valid: Option<bool> = check.take(0)?;
    if !valid.ok_or_else(|| AppError::internal("db.unexpected"))? {
        return Err(AppError::new("recruitment.not_an_email").on_field("email"));
    }
    let name = name_of(&mail.arrived);
    if name.is_empty() {
        return Err(AppError::new("recruitment.say_the_name").on_field("name"));
    }
    let stage = hiring::first_open_stage(handle, &opening.company).await?;
    // The letter's own id when it was claimed, so a letter read again writes
    // the applicant under the same id and keeps each file once.
    let id = if mail.arrived.record.is_empty() {
        xlarge_platform::ids::new_id()
    } else {
        mail.arrived.record.clone()
    };
    let about = format!("applicant:{id}");
    // A file refused for what it is leaves a note in its place; the CV is
    // chosen among the files that were kept.
    let mut kept = Vec::new();
    for file in &mail.files {
        let one = files::attach_once_or_note(
            handle,
            ctx.files(),
            ctx.tenant(),
            ctx.actor(),
            NewAttachment {
                name: &file.name,
                content_type: &file.content_type,
                bytes: file.bytes.clone(),
                about: Some(about.clone()),
                retention: Retention::Ordinary,
            },
        )
        .await?;
        if one.left_out.is_none() {
            kept.push((file, one.attachment.id));
        }
    }
    let shapes: Vec<&IncomingFile> = kept.iter().map(|(file, _)| *file).collect();
    let cv = cv_index(&shapes).map(|at| kept[at].1.clone());
    handle
        .guarded(
            "CREATE type::record('applicant', $id) SET
                 company = type::record('company', $company),
                 opening = type::record('job_opening', $opening), name = $name,
                 email = $email, phone = NONE, notes = $notes ?? NONE,
                 cv = $cv ?? NONE, stage = type::record('recruitment_stage', $stage),
                 created_by = type::record('app_user', $me);
             CREATE applicant_move SET company = type::record('company', $company),
                 applicant = type::record('applicant', $id),
                 to_stage = type::record('recruitment_stage', $stage),
                 by = type::record('app_user', $me);",
        )
        .bind("company", &opening.company)
        .bind("id", &id)
        .bind("opening", &opening.id)
        .bind("name", &name)
        .bind("email", email.to_string())
        .bind("notes", notes_of(&mail.arrived))
        .bind("cv", cv)
        .bind("stage", &stage)
        .bind("me", ctx.actor())
        .run()
        .await?;
    Ok(id)
}

/// A reply written on the applicant, sent back to the address they wrote from.
pub async fn reply(ctx: &Ctx, input: Replying) -> Result<ApplicantShown> {
    let row = hiring::applicant_row(ctx.handle(), &input.id).await?;
    company::write_company(ctx.handle(), Some(&row.company))?;
    if row.erased {
        return Err(AppError::new("recruitment.applicant_erased").on_field("id"));
    }
    let email = row
        .email
        .clone()
        .filter(|email| !email.is_empty())
        .ok_or_else(|| AppError::new("recruitment.no_address").on_field("email"))?;
    let body = input.body.trim();
    if body.is_empty() || body.chars().count() > 8000 {
        return Err(AppError::new("recruitment.say_the_reply").on_field("body"));
    }
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('applicant_reply', $id) SET
                 company = type::record('company', $company),
                 applicant = type::record('applicant', $applicant), body = $body,
                 by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("company", &row.company)
        .bind("applicant", &row.id)
        .bind("body", body)
        .bind("me", ctx.actor())
        .run()
        .await?;
    let subject = say(
        "recruitment.mail.reply_subject",
        &[("opening", &row.opening_title)],
    );
    outgoing::queue(
        ctx,
        Outgoing {
            kind: "recruitment.reply".into(),
            about: format!("applicant_reply:{id}"),
            address: email,
            subject,
            body: body.to_string(),
            files: Vec::new(),
            draft: false,
            for_whom: Some(format!("applicant:{}", row.id)),
        },
    )
    .await?;
    hiring::applicant(ctx, &row.id).await
}

fn name_of(arrived: &incoming::Arrived) -> String {
    let named = arrived
        .from_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if let Some(name) = named {
        return name.chars().take(200).collect();
    }
    arrived
        .from_address
        .split('@')
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(200)
        .collect()
}

fn notes_of(arrived: &incoming::Arrived) -> Option<String> {
    let subject = arrived.subject.trim();
    let body = arrived.body.trim();
    let text = match (subject.is_empty(), body.is_empty()) {
        (true, true) => return None,
        (false, true) => subject.to_string(),
        (true, false) => body.to_string(),
        (false, false) => format!("{subject}\n\n{body}"),
    };
    let text: String = text.chars().take(4000).collect();
    if text.is_empty() { None } else { Some(text) }
}

/// A CV is a PDF, a word file or a picture. Anything else is still kept,
/// and is the CV when nothing else looks like one.
fn cv_index(files: &[&IncomingFile]) -> Option<usize> {
    let looks = |file: &&IncomingFile| {
        let name = file.name.to_ascii_lowercase();
        let kind = file.content_type.to_ascii_lowercase();
        name.ends_with(".pdf")
            || name.ends_with(".doc")
            || name.ends_with(".docx")
            || kind.contains("pdf")
            || kind.contains("word")
            || kind.starts_with("image/")
    };
    files
        .iter()
        .position(looks)
        .or_else(|| (!files.is_empty()).then_some(0))
}
