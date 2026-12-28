//! Published pages: the missing page, the sitemap, robots, rendered pages, the cookie choice and the read API.

use super::*;

/// A page that is not published. A redirect is followed. No script: the
/// page is read as it stands.
pub(super) async fn missing(
    State(api): State<Api>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    if method == Method::GET
        && let Some(html) = rendered(&api, tenant.as_ref(), uri.path(), &headers).await
    {
        let button = chat_button(&api, tenant.as_ref(), uri.path(), &headers).await;
        let response = document_button(StatusCode::OK, "text/html; charset=utf-8", html, &button);
        return remember_visit(&api, tenant.as_ref(), uri.path(), &headers, response).await;
    }
    // A published page is read at its language-prefixed address; a bare path
    // moves there, in the language the browser asks for (spec 179).
    if method == Method::GET
        && let Some(path) = bare_language_path(&api, tenant.as_ref(), uri.path()).await
    {
        let hop = format!("/{}{}", language_of(&headers), path);
        return match Response::builder()
            .status(StatusCode::MOVED_PERMANENTLY)
            .header(axum::http::header::LOCATION, hop)
            .body(Body::empty())
        {
            Ok(response) => response,
            Err(_) => missing_page(&headers),
        };
    }
    if method == Method::GET
        && let Some(hop) = redirect_to(&api, tenant.as_ref(), uri.path()).await
    {
        if hop.status == 404 {
            return missing_page(&headers);
        }
        let status = match hop.status {
            302 => StatusCode::FOUND,
            308 => StatusCode::from_u16(308).unwrap_or(StatusCode::MOVED_PERMANENTLY),
            301 => StatusCode::MOVED_PERMANENTLY,
            _ => {
                if hop.permanent {
                    StatusCode::MOVED_PERMANENTLY
                } else {
                    StatusCode::FOUND
                }
            }
        };
        return match Response::builder()
            .status(status)
            .header(axum::http::header::LOCATION, hop.to_path)
            .body(Body::empty())
        {
            Ok(response) => response,
            Err(_) => missing_page(&headers),
        };
    }
    missing_page(&headers)
}

pub(super) async fn sitemap(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    match paths_of(&api, tenant.as_ref()).await {
        Some(paths) => document(
            StatusCode::OK,
            "application/xml; charset=utf-8",
            xlarge_module_website::published::sitemap(&paths),
        ),
        None => missing_page(&headers),
    }
}

pub(super) async fn robots(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    match paths_of(&api, tenant.as_ref()).await {
        Some(paths) => {
            let deny = quiet_of(&api, tenant.as_ref()).await.unwrap_or_default();
            document(
                StatusCode::OK,
                "text/plain; charset=utf-8",
                xlarge_module_website::published::robots_ruled(&paths, &deny),
            )
        }
        None => missing_page(&headers),
    }
}

async fn quiet_of(api: &Api, tenant: Option<&Extension<TenantId>>) -> Option<Vec<String>> {
    let tenant = &tenant?.0;
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    xlarge_module_website::published::quiet_paths(&handle)
        .await
        .ok()
}

async fn paths_of(api: &Api, tenant: Option<&Extension<TenantId>>) -> Option<Vec<String>> {
    let tenant = &tenant?.0;
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    xlarge_module_website::published::paths(&handle).await.ok()
}

/// The bare path of a published page, when it has one to move to. The home
/// page is already `/`; a draft or an unknown path is not.
async fn bare_language_path(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    path: &str,
) -> Option<String> {
    let tenant = &tenant?.0;
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    xlarge_module_website::published::is_page(&handle, path)
        .await
        .ok()?
        .then(|| path.to_string())
}

/// A published page at this path, as HTML. A draft, an archived page and a
/// path that is not one address are absent, so the caller can still redirect
/// or answer 404.
async fn rendered(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    path: &str,
    headers: &HeaderMap,
) -> Option<String> {
    let tenant = &tenant?.0;
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    // The home page stays at `/`; every other page is read under its language
    // prefix, and the bare path moves there below.
    if path != "/" && xlarge_module_website::published::language_of(path).is_none() {
        return None;
    }
    let shown = xlarge_module_website::published::shown(&handle, path)
        .await
        .ok()??;
    let language = xlarge_module_website::published::language_of(path)
        .map(|(language, _)| language)
        .unwrap_or_else(|| language_of(headers));
    let puzzle = shown
        .blocks
        .iter()
        .any(|block| block.kind == "form")
        .then(xlarge_module_website::captcha::issue);
    let bits = xlarge_module_website::parity::chrome(&handle)
        .await
        .unwrap_or_default();
    let chrome = xlarge_module_website::parity::SiteChrome {
        favicon: bits.favicon.as_deref(),
        head: bits.head.as_deref(),
        footer: bits.footer.as_deref(),
        cookies: bits.cookies,
        menu: &bits.menu,
    };
    Some(xlarge_module_website::draw::page_chrome(
        &shown,
        language,
        puzzle.as_ref(),
        Some(&chrome),
    ))
}

/// A first-party note of the page, and the cookie that names the visitor
/// when they did not have one yet. A failure still shows the page.
async fn remember_visit(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    path: &str,
    headers: &HeaderMap,
    mut response: Response,
) -> Response {
    let Some(tenant) = tenant else {
        return response;
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return response;
    };
    let cookie = headers
        .get(axum::http::header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let (token, fresh) = match xlarge_module_website::parity::visit_token(cookie) {
        Some(token) => (token, false),
        None => {
            let (secret, _) = xlarge_module_website::parity::fresh_visit();
            (secret, true)
        }
    };
    let country = headers
        .get("x-country")
        .and_then(|value| value.to_str().ok());
    if xlarge_module_website::parity::note_visit(&handle, &token, path, country)
        .await
        .is_err()
    {
        return response;
    }
    if fresh {
        let set = format!("xl_visit={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000");
        if let Ok(value) = axum::http::HeaderValue::from_str(&set) {
            response
                .headers_mut()
                .insert(axum::http::header::SET_COOKIE, value);
        }
    }
    response
}

pub(super) async fn cookies_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(ctx) =
        xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str()).await
    else {
        return missing_page(&headers);
    };
    // What a visitor allows or takes back is kept, read-only or not.
    let ctx = ctx.still_writing_in("website");
    let cookie = headers
        .get(axum::http::header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let (token, fresh) = match xlarge_module_website::parity::visit_token(cookie) {
        Some(token) => (token, false),
        None => {
            let (secret, _) = xlarge_module_website::parity::fresh_visit();
            (secret, true)
        }
    };
    if xlarge_module_website::parity::record_choice(
        ctx.handle(),
        &token,
        fields.contains_key("statistics"),
        fields.contains_key("marketing"),
    )
    .await
    .is_err()
    {
        return missing_page(&headers);
    }
    let language = language_of(&headers);
    let title = xlarge_module_website::draw::word(language, "website.cookies.saved");
    let html = format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><main><h1>{title}</h1></main></body></html>"
    );
    let mut response = document(StatusCode::OK, "text/html; charset=utf-8", html);
    if fresh {
        let set = format!("xl_visit={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000");
        if let Ok(value) = axum::http::HeaderValue::from_str(&set) {
            response
                .headers_mut()
                .insert(axum::http::header::SET_COOKIE, value);
        }
    }
    response
}

/// Published pages and the menu, as JSON. A draft is not in the list.
pub(super) async fn site_json(
    State(api): State<Api>,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return json_missing();
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return json_missing();
    };
    match xlarge_module_website::published::site(&handle).await {
        Ok(site) => json_of(&site),
        Err(_) => json_missing(),
    }
}

/// The published home page, as JSON.
pub(super) async fn home_json(
    State(api): State<Api>,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    page_at(&api, tenant.as_ref(), "/").await
}

/// One published page, as JSON. A draft is the same 404 as a missing page.
pub(super) async fn page_json(
    State(api): State<Api>,
    Path(slug): Path<String>,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    page_at(&api, tenant.as_ref(), &format!("/{slug}")).await
}
