//! The language a person reads in, and the one their workspace starts its
//! people in (spec 210, Design 3).
//!
//! A signed-in request is answered in the person's own language, then the
//! workspace's, then the device's (`x-xl-language`, then `Accept-Language`),
//! then `en`: `i18n::negotiate_signed_in` decides, and `negotiate_for` reads
//! the two stored choices for it. A stranger, a customer following their
//! portal link and a guest at a table are not the workspace's people, so the
//! device decides for them alone, as before.
//!
//! Both choices are optional: a person and a workspace from before this
//! existed have none and read as they did. A tag is kept only when the
//! registry knows it, whole (`known`); anything else is refused with a code
//! and never stored.

use serde::{Deserialize, Serialize};

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::i18n::{self, Locale};
use crate::identity::Principal;

/// The one row of the workspace's own settings (`workspace_setting`).
pub const SETTINGS_ROW: &str = "the";

/// The two stored choices a signed-in request is answered by.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Chosen {
    /// The person's own, or none.
    pub person: Option<String>,
    /// The workspace's, or none.
    pub workspace: Option<String>,
}

/// What both setting actions are sent: a tag, or none (or nothing) to clear.
/// Nothing else: an account named beside it is refused, never followed, so
/// a person sets their own language and nobody else's.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    #[serde(default)]
    pub language: Option<String>,
}

/// Whether this caller is one of the workspace's people, whose choices and
/// whose workspace's decide before the device. A portal customer, a guest
/// and a stranger are not.
fn is_a_member(principal: &Principal) -> bool {
    principal.portal.is_none() && principal.guest.is_none() && !principal.is_stranger()
}

/// A tag to keep, from what was sent: none to clear, the registry's own
/// spelling of a tag it knows, or `code` on the `language` field.
pub fn accepted(asked: Option<&str>, code: &str) -> Result<Option<String>> {
    match asked.map(str::trim).filter(|tag| !tag.is_empty()) {
        None => Ok(None),
        Some(tag) => i18n::known(tag)
            .map(|locale| Some(locale.tag.clone()))
            .ok_or_else(|| AppError::new(code).on_field("language")),
    }
}

/// The person's and the workspace's choices, as this caller reads them: none
/// of either for a caller that is not one of the workspace's people.
pub async fn chosen(ctx: &Ctx) -> Result<Chosen> {
    let principal = ctx.principal();
    if !is_a_member(principal) {
        return Ok(Chosen::default());
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "RETURN type::record('app_user', $person).language;
             RETURN type::record('workspace_setting', $row).language;",
        )
        .bind(("person", principal.user.clone()))
        .bind(("row", SETTINGS_ROW))
        .await
        .map_err(AppError::from)?;
    let person: Option<String> = response.take(0).map_err(AppError::from)?;
    let workspace: Option<String> = response.take(1).map_err(AppError::from)?;
    Ok(Chosen { person, workspace })
}

/// The language a signed-in request is answered in: the person's, the
/// workspace's, the device's, `en` (`i18n::negotiate_request_signed_in`).
pub async fn negotiate_for(ctx: &Ctx, headers: &http::HeaderMap) -> Result<&'static Locale> {
    let chosen = chosen(ctx).await?;
    Ok(i18n::negotiate_request_signed_in(
        chosen.person.as_deref(),
        chosen.workspace.as_deref(),
        headers,
    ))
}

/// Set or clear the caller's own language, on their own account and nobody
/// else's: the account is the session's, never one the caller names.
pub async fn set_own(ctx: &Ctx, asked: Option<&str>) -> Result<Option<String>> {
    let language = accepted(asked, "auth.language.unknown")?;
    let principal = ctx.principal();
    if !is_a_member(principal) {
        return Err(AppError::forbidden("identity.person_only"));
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "UPDATE type::record('app_user', $id) SET language = $language ?? NONE
             RETURN record::id(id) AS id, language",
        )
        .bind(("id", principal.user.clone()))
        .bind(("language", language.clone()))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("identity.user_not_found"))?;
    Ok(language)
}

/// The workspace's language, or none when it chose none: what the machine
/// writes in when nobody in particular reads it.
pub async fn of_workspace(handle: &crate::db::Handle) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("RETURN type::record('workspace_setting', $row).language;")
        .bind(("row", SETTINGS_ROW))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Set or clear the workspace's language. The owner's: the action's
/// permission says so, and this writes the one settings row.
pub async fn set_workspace(ctx: &Ctx, asked: Option<&str>) -> Result<Option<String>> {
    let language = accepted(asked, "tenant.language.unknown")?;
    ctx.handle()
        .conn()
        .query("UPSERT type::record('workspace_setting', $row) SET language = $language ?? NONE")
        .bind(("row", SETTINGS_ROW))
        .bind(("language", language.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(language)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_the_registry_does_not_know_is_refused_when_set() {
        for asked in ["xx", "de-CH", "english", "tr;q=1", "../en"] {
            let refused = accepted(Some(asked), "auth.language.unknown").expect_err(asked);
            assert_eq!(refused.code, "auth.language.unknown", "{asked}");
            assert_eq!(refused.field.as_deref(), Some("language"), "{asked}");
        }
        assert_eq!(accepted(Some("DE"), "c").expect("de"), Some("de".into()));
        assert_eq!(accepted(Some(" tr "), "c").expect("tr"), Some("tr".into()));
        assert_eq!(accepted(None, "c").expect("cleared"), None);
        assert_eq!(accepted(Some(""), "c").expect("cleared"), None);
    }
}
