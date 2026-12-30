//! Ready texts (spec 122): the workspace's texts for a kind of record, with
//! placeholders from a closed list per kind, each a published field of the
//! module that holds that record (contract rule 10), checked when the text is
//! saved and filled through that module's door when a screen asks.

use std::collections::BTreeMap;

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Filled, Filling, ReadyText, TextFilter, Writing};

const FIELDS: &str =
    "record::id(id) AS id, title, category, language, kind, subject, body, archived, version";

const STALE: &str = "{\"code\":\"content_templates.stale\",\"field\":\"version\"}";

const LANGUAGES: [&str; 3] = ["en", "tr", "de"];

/// Every kind's placeholders. `today` is everybody's.
pub fn placeholders(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "partner" => &["partner.name", "partner.code", "today"],
        "quote" => &["quote.code", "quote.partner", "quote.valid_until", "today"],
        "order" => &["order.code", "order.partner", "today"],
        "invoice" => &[
            "invoice.number",
            "invoice.due_on",
            "invoice.partner",
            "today",
        ],
        "sample" => &[
            "sample.code",
            "sample.description",
            "sample.partner",
            "today",
        ],
        "person" => &["person.name", "today"],
        _ => return None,
    })
}

/// The placeholders a body names, in the order written: `{word.word}` or
/// `{word}`; a brace that names nothing is text.
pub fn named_in(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        let inside = &after[..close];
        if !inside.is_empty()
            && inside
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '_' || c == '.')
        {
            out.push(inside.to_string());
            rest = &after[close + 1..];
        } else {
            rest = after;
        }
    }
    out
}

fn checked(kind: &str, body: &str) -> Result<()> {
    let allowed = placeholders(kind)
        .ok_or_else(|| AppError::new("content_templates.no_such_kind").on_field("kind"))?;
    if let Some(unknown) = named_in(body)
        .into_iter()
        .find(|name| !allowed.contains(&name.as_str()))
    {
        return Err(AppError::new("content_templates.no_such_placeholder")
            .with("placeholder", unknown)
            .with("allowed", allowed.join(", "))
            .on_field("body"));
    }
    Ok(())
}

/// A subject is checked against the same closed list as the body, and says so
/// on its own field when one is wrong.
fn checked_subject(kind: &str, subject: Option<&str>) -> Result<()> {
    let Some(subject) = subject else {
        return Ok(());
    };
    let allowed = placeholders(kind)
        .ok_or_else(|| AppError::new("content_templates.no_such_kind").on_field("kind"))?;
    if let Some(unknown) = named_in(subject)
        .into_iter()
        .find(|name| !allowed.contains(&name.as_str()))
    {
        return Err(AppError::new("content_templates.no_such_placeholder")
            .with("placeholder", unknown)
            .with("allowed", allowed.join(", "))
            .on_field("subject"));
    }
    Ok(())
}

pub async fn text(handle: &Handle, id: &str) -> Result<ReadyText> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('ready_text', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<ReadyText> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("content_templates.no_such_text").with("id", id))
}

/// The texts in use, by kind and language where asked, searched by folded
/// words of their title, category and body.
pub async fn texts(handle: &Handle, filter: TextFilter) -> Result<Vec<ReadyText>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM ready_text WHERE archived = false
                 AND (($kind ?? NONE) = NONE OR kind = $kind)
                 AND (($language ?? NONE) = NONE OR language = $language)
                 ORDER BY kind, title"
        ))
        .bind(("kind", tidy(filter.kind)))
        .bind(("language", tidy(filter.language)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ReadyText> = found.take(0).map_err(AppError::from)?;
    let words: Vec<String> = tidy(filter.query)
        .map(|query| {
            query
                .split_whitespace()
                .map(xlarge_platform::import::fold)
                .collect()
        })
        .unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter(|one| {
            let text = xlarge_platform::import::fold(&format!(
                "{} {} {} {}",
                one.title,
                one.category.as_deref().unwrap_or(""),
                one.subject.as_deref().unwrap_or(""),
                one.body
            ));
            words.iter().all(|word| text.contains(word.as_str()))
        })
        .collect())
}

/// A new text, or a text changed at the version read: a field not sent keeps
/// what it was; its placeholders are checked against its kind's.
pub async fn write(ctx: &Ctx, input: Writing) -> Result<ReadyText> {
    let handle = ctx.handle();
    let title = tidy(input.title);
    if title
        .as_deref()
        .is_some_and(|title| title.chars().count() > 200)
    {
        return Err(AppError::new("content_templates.say_the_title").on_field("title"));
    }
    let language = tidy(input.language);
    if language
        .as_deref()
        .is_some_and(|language| !LANGUAGES.contains(&language))
    {
        return Err(AppError::new("content_templates.no_such_language").on_field("language"));
    }
    let category = tidy(input.category);
    let subject = tidy(input.subject);
    if subject
        .as_deref()
        .is_some_and(|subject| subject.chars().count() > 200)
    {
        return Err(AppError::new("content_templates.say_the_subject").on_field("subject"));
    }
    let body = tidy(input.body);
    match tidy(input.id) {
        None => {
            let title = title.ok_or_else(|| {
                AppError::new("content_templates.say_the_title").on_field("title")
            })?;
            let kind = tidy(input.kind)
                .ok_or_else(|| AppError::new("content_templates.no_such_kind").on_field("kind"))?;
            let body = body
                .ok_or_else(|| AppError::new("content_templates.say_the_text").on_field("body"))?;
            checked(&kind, &body)?;
            checked_subject(&kind, subject.as_deref())?;
            let id = xlarge_platform::ids::new_id();
            handle
                .guarded(
                    "CREATE type::record('ready_text', $id) SET title = $title,
                         category = $category ?? NONE, language = $language ?? 'tr',
                         kind = $kind, subject = $subject ?? NONE, body = $body;",
                )
                .bind("id", &id)
                .bind("title", title)
                .bind("category", category)
                .bind("language", language)
                .bind("kind", kind)
                .bind("subject", subject)
                .bind("body", body)
                .run()
                .await?;
            text(handle, &id).await
        }
        Some(id) => {
            let was = text(handle, &id).await?;
            let kind = tidy(input.kind).unwrap_or(was.kind.clone());
            checked(&kind, body.as_deref().unwrap_or(&was.body))?;
            checked_subject(&kind, subject.as_deref().or(was.subject.as_deref()))?;
            let version = input.version.unwrap_or(was.version);
            handle
                .guarded(format!(
                    "LET $done = (UPDATE type::record('ready_text', $id)
                         SET title = $title ?? title, category = $category ?? category,
                             language = $language ?? language, kind = $kind,
                             subject = $subject ?? subject,
                             body = $body ?? body, version = version + 1
                         WHERE version = $version RETURN VALUE id);
                     IF array::len($done) = 0 {{ THROW '{STALE}' }};"
                ))
                .bind("id", &was.id)
                .bind("version", version)
                .bind("title", title)
                .bind("category", category)
                .bind("language", language)
                .bind("kind", kind)
                .bind("subject", subject)
                .bind("body", body)
                .run()
                .await?;
            text(handle, &was.id).await
        }
    }
}

pub async fn archive(ctx: &Ctx, id: &str, version: i64, archived: bool) -> Result<ReadyText> {
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('ready_text', $id)
                 SET archived = $archived, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", id.trim())
        .bind("version", version)
        .bind("archived", archived)
        .run()
        .await?;
    text(ctx.handle(), id).await
}

/// What the record a screen is about says, by placeholder, read through the
/// door of the module that holds it; nothing where it is not there.
async fn words(ctx: &Ctx, kind: &str, about: &str) -> Result<BTreeMap<String, String>> {
    let handle = ctx.handle();
    let mut words = BTreeMap::new();
    match kind {
        "partner" if ctx.workspace_keeps_records("partners").await? => {
            if let Some(partner) = xlarge_module_partners::published::by_id(handle, about).await? {
                words.insert("partner.name".into(), partner.name);
                words.insert("partner.code".into(), partner.code);
            }
        }
        "quote" if ctx.workspace_keeps_records("sales").await? => {
            words.extend(
                xlarge_module_sales::published::quote_words(handle, about)
                    .await?
                    .unwrap_or_default(),
            );
        }
        "order" if ctx.workspace_keeps_records("sales").await? => {
            words.extend(
                xlarge_module_sales::published::order_words(handle, about)
                    .await?
                    .unwrap_or_default(),
            );
        }
        "invoice" if ctx.workspace_keeps_records("invoice").await? => {
            words.extend(
                xlarge_module_invoice::published::invoice_words(handle, about)
                    .await?
                    .unwrap_or_default(),
            );
        }
        "sample" if ctx.workspace_keeps_records("lab_samples").await? => {
            // The laboratory's sample, asked through the platform's lookups
            // by name (spec 207 step 1.4): nothing in a build without it.
            #[derive(serde::Deserialize)]
            struct Sample {
                code: String,
                description: String,
                partner_name: Option<String>,
            }
            let found = xlarge_platform::lookup::ask::<Option<Sample>>(
                handle,
                "lab_samples.sample",
                serde_json::json!({ "id": about }),
            )
            .await?
            .flatten();
            if let Some(sample) = found {
                words.insert("sample.code".into(), sample.code);
                words.insert("sample.description".into(), sample.description);
                if let Some(partner) = sample.partner_name {
                    words.insert("sample.partner".into(), partner);
                }
            }
        }
        "person" if ctx.workspace_keeps_records("employees").await? => {
            if let Some(card) = xlarge_module_employees::published::card(handle, about).await? {
                words.insert("person.name".into(), card.name);
            }
        }
        _ => {}
    }
    words.insert(
        "today".into(),
        ctx.today().date.format("%d.%m.%Y").to_string(),
    );
    Ok(words)
}

/// A ready text filled from the record a screen is about: each placeholder
/// its words, one nothing fills left as it was written and named in
/// `missing`.
pub async fn fill(ctx: &Ctx, input: Filling) -> Result<Filled> {
    let found = text(ctx.handle(), &input.text).await?;
    let about = tidy(input.about).unwrap_or_default();
    let words = if about.is_empty() {
        let mut only = BTreeMap::new();
        only.insert(
            "today".to_string(),
            ctx.today().date.format("%d.%m.%Y").to_string(),
        );
        only
    } else {
        words(ctx, &found.kind, &about).await?
    };
    let mut filled = found.body.clone();
    let mut missing = Vec::new();
    for name in named_in(&found.body) {
        match words.get(&name) {
            Some(value) => filled = filled.replace(&format!("{{{name}}}"), value),
            None => {
                if !missing.contains(&name) {
                    missing.push(name);
                }
            }
        }
    }
    let subject = found.subject.map(|subject| {
        let mut filled = subject;
        for name in named_in(&filled) {
            if let Some(value) = words.get(&name) {
                filled = filled.replace(&format!("{{{name}}}"), value);
            }
        }
        filled
    });
    Ok(Filled {
        text: filled,
        subject,
        missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_names_its_placeholders_and_nothing_else() {
        assert_eq!(
            named_in("Dear {partner.name}, {today}. {Not one} {} {a b} {quote.code}"),
            ["partner.name", "today", "quote.code"]
        );
        assert!(checked("quote", "For {quote.partner} until {quote.valid_until}").is_ok());
        assert_eq!(
            checked("quote", "{invoice.number}")
                .map_err(|err| err.code)
                .unwrap_err(),
            "content_templates.no_such_placeholder"
        );
    }
}
