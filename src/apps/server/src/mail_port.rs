//! Answers the platform's mail-template port with `content_templates`'s ready
//! texts (ADR 0050). The call lives here so `modules.rs` still names each
//! module once.
//!
//! Only a text with a subject is a mail template: a text without one is words
//! for a screen's box. A template's language is its own, and its placeholders
//! are filled from the record through the module doors `content_templates`
//! already asks, never read here.

use std::future::Future;
use std::pin::Pin;

use xlarge_module_content_templates::model::{Filling, TextFilter};
use xlarge_module_content_templates::texts;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::mail_templates::{Ask, Filled, Known, MailTemplates};

struct FromReadyTexts;

impl MailTemplates for FromReadyTexts {
    fn fill<'a>(
        &'a self,
        ctx: &'a Ctx,
        asked: &'a Ask,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Filled>>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.workspace_has("content_templates") {
                return Ok(None);
            }
            let filled = match texts::fill(
                ctx,
                Filling {
                    text: asked.template.to_string(),
                    about: Some(asked.about.to_string()),
                },
            )
            .await
            {
                Ok(filled) => filled,
                Err(err) if err.code == "content_templates.no_such_text" => return Ok(None),
                Err(err) => return Err(err),
            };
            let found = texts::text(ctx.handle(), asked.template).await?;
            Ok(Some(Filled {
                id: found.id,
                title: found.title,
                language: found.language,
                subject: filled.subject,
                body: filled.text,
                missing: filled.missing,
            }))
        })
    }

    fn of_kind<'a>(
        &'a self,
        ctx: &'a Ctx,
        kind: &'a str,
        language: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Known>>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.workspace_has("content_templates") {
                return Ok(Vec::new());
            }
            let rows = texts::texts(
                ctx.handle(),
                TextFilter {
                    kind: Some(kind.to_string()),
                    language: language.map(str::to_string),
                    query: None,
                },
            )
            .await?;
            Ok(rows
                .into_iter()
                .filter_map(|one| {
                    Some(Known {
                        id: one.id,
                        title: one.title,
                        language: one.language,
                        subject: one.subject?,
                    })
                })
                .collect())
        })
    }
}

static READY_TEXTS: FromReadyTexts = FromReadyTexts;

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_platform::mail_templates::wire(&READY_TEXTS);
}
