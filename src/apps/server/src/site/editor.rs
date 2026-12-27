//! The block editor on the site host.

use super::*;

/// The token a writer already showed: the bearer, or the session field the
/// editor echoed because a site host has no cookie. The field is never a
/// block, and this does not log the token.
pub(super) fn presented_token(
    headers: &HeaderMap,
    fields: Option<&HashMap<String, String>>,
) -> Option<String> {
    if let Some(value) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        let mut parts = value.splitn(2, char::is_whitespace);
        let scheme = parts.next().unwrap_or("");
        let token = parts.next().unwrap_or("").trim();
        if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
            return Some(token.to_string());
        }
    }
    let token = fields?.get("session")?.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// A person's session that may write the website, and is not looking only,
/// opened as the door opens one. A ticket for listening and a connector's
/// token are no session here either (`Principal::refuse_unless_a_session`).
/// Anyone else gets the same 404 as a missing page, so the editor is not
/// advertised.
async fn editor_session(
    api: &Api,
    tenant: &TenantId,
    headers: &HeaderMap,
    fields: Option<&HashMap<String, String>>,
) -> Option<(xlarge_platform::context::Ctx, String)> {
    let token = presented_token(headers, fields)?;
    let ctx = xlarge_platform::context::Ctx::open(&api.db, &api.files, tenant.as_str(), &token)
        .await
        .ok()?;
    let principal = ctx.principal();
    principal.refuse_unless_a_session().ok()?;
    if principal.view_only || !principal.reaches("website") {
        return None;
    }
    if !xlarge_platform::permission::allows_for(principal, "website.write") {
        return None;
    }
    Some((ctx, token))
}

/// A save somebody else must approve first.
const WAITS: &str = "website.editor.waiting";

fn editor_refusal(headers: &HeaderMap, code: &str) -> Response {
    if code == "website.not_found" {
        return missing_page(headers);
    }
    let status = match code {
        "website.stale" => StatusCode::CONFLICT,
        WAITS => StatusCode::ACCEPTED,
        _ => StatusCode::BAD_REQUEST,
    };
    let language = language_of(headers);
    let title = escape(&xlarge_module_website::draw::word(
        language,
        "website.editor.title",
    ));
    let sentence = escape(&xlarge_module_website::draw::word(language, code));
    let html = format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1><p>{sentence}</p></body></html>"
    );
    document(status, HTML, html)
}

/// The block editor. A draft is editable; a stranger is not told it exists.
pub(super) async fn edit_page(
    State(api): State<Api>,
    Path(id): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Some((ctx, token)) = editor_session(&api, &tenant.0, &headers, None).await else {
        return missing_page(&headers);
    };
    match xlarge_module_website::editor::open(ctx.handle(), &id, language_of(&headers), &token)
        .await
    {
        Ok(html) => document(StatusCode::OK, HTML, html),
        Err(err) => editor_refusal(&headers, &err.code),
    }
}

/// Save, or rearrange, or redraw the preview. The session field is taken off
/// before the form is read, so it cannot become a block. A save is the
/// registry's `website.save_blocks`, called as the person: checked as every
/// write is, and in the audit chain.
pub(super) async fn edit_submit(
    State(api): State<Api>,
    Path(id): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(mut fields): Form<HashMap<String, String>>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Some((ctx, token)) = editor_session(&api, &tenant.0, &headers, Some(&fields)).await else {
        return missing_page(&headers);
    };
    fields.remove("session");
    let save = async |save: xlarge_module_website::model::BlocksSave| {
        let input = serde_json::to_value(&save)
            .map_err(|_| xlarge_platform::error::AppError::internal("website.editor.bad"))?;
        let did = api
            .registry
            .dispatch(&ctx, "website.save_blocks", input)
            .await?;
        // The page is as it was until somebody approves: not one to show as
        // saved.
        if did.approval.is_some() {
            return Err(xlarge_platform::error::AppError::conflict(WAITS));
        }
        xlarge_module_website::actions::get(ctx.handle(), &save.id).await
    };
    match xlarge_module_website::editor::submit(
        ctx.handle(),
        &id,
        &fields,
        language_of(&headers),
        &token,
        save,
    )
    .await
    {
        Ok(xlarge_module_website::editor::Submission::Editor(html)) => {
            document(StatusCode::OK, HTML, html)
        }
        Ok(xlarge_module_website::editor::Submission::Preview(html)) => {
            document(StatusCode::OK, HTML, html)
        }
        Err(err) => editor_refusal(&headers, &err.code),
    }
}
