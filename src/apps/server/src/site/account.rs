//! Sign up, the newsletter and the collect form.

use super::*;

#[derive(serde::Deserialize)]
pub(super) struct LinkQuery {
    #[serde(default)]
    t: String,
}

/// The workspace's database when it has the customer portal live. Without
/// the portal there is no sign-up page, and a post there makes nobody.
async fn portal_workspace(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
) -> Option<xlarge_platform::db::Handle> {
    let tenant = tenant?;
    let live = xlarge_platform::entitlement::live(&api.db, tenant.0.as_str())
        .await
        .ok()?;
    if !live.contains("customer_portal") {
        return None;
    }
    for_a_visitor(&api.db, &tenant.0).await.ok()
}

pub(super) async fn account_sign_up(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    if portal_workspace(&api, tenant.as_ref()).await.is_none() {
        return missing_page(&headers);
    }
    let language = language_of(&headers);
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_customer_portal::account::sign_up_page(language, None),
    )
}

/// The first half of a sign-up. Every address that passes the form's checks
/// is answered with the same page; a link to finish goes by mail.
pub(super) async fn account_sign_up_post(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    if portal_workspace(&api, tenant.as_ref()).await.is_none() {
        return missing_page(&headers);
    }
    let (Some(tenant), Some(base)) = (tenant.as_ref(), feed_origin(&headers)) else {
        return missing_page(&headers);
    };
    let Ok(ctx) =
        xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str()).await
    else {
        return missing_page(&headers);
    };
    let language = language_of(&headers);
    let name = fields.get("name").map(String::as_str).unwrap_or("");
    let email = fields.get("email").map(String::as_str).unwrap_or("");
    let accepted = fields.get("accepted").map(String::as_str).unwrap_or("");
    match xlarge_module_customer_portal::account::ask_sign_up(
        &ctx, name, email, accepted, &base, language,
    )
    .await
    {
        Ok(()) => document(
            StatusCode::OK,
            HTML,
            xlarge_module_customer_portal::account::sign_up_sent(language),
        ),
        Err(err) => sign_up_refused(language, err.code.as_str()),
    }
}

/// A refused sign-up: the not-now page while the portal or partners is
/// read-only, and the form with the reason for anything else.
fn sign_up_refused(language: &str, code: &str) -> Response {
    if code == "entitlement.read_only" {
        return document(
            StatusCode::SERVICE_UNAVAILABLE,
            HTML,
            xlarge_module_customer_portal::account::sign_up_not_now(language),
        );
    }
    document(
        StatusCode::BAD_REQUEST,
        HTML,
        xlarge_module_customer_portal::account::sign_up_page(language, Some(code)),
    )
}

/// The page the mailed link opens: a button, so that a mail scanner opening
/// the link finishes nothing.
pub(super) async fn account_sign_up_confirm_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Query(query): Query<LinkQuery>,
) -> Response {
    if query.t.is_empty() || portal_workspace(&api, tenant.as_ref()).await.is_none() {
        return missing_page(&headers);
    }
    let language = language_of(&headers);
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_customer_portal::account::sign_up_gate(language, &query.t),
    )
}

/// The second half: the address is proved, and the partner and the portal
/// link are made. The link is shown once.
pub(super) async fn account_sign_up_confirm(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    if portal_workspace(&api, tenant.as_ref()).await.is_none() {
        return missing_page(&headers);
    }
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(ctx) =
        xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str()).await
    else {
        return missing_page(&headers);
    };
    let language = language_of(&headers);
    let token = fields.get("t").map(String::as_str).unwrap_or("");
    match xlarge_module_customer_portal::account::confirm_sign_up(&ctx, token).await {
        Ok(issued) => document(
            StatusCode::OK,
            HTML,
            xlarge_module_customer_portal::account::sign_up_done(language, &issued.secret_link),
        ),
        Err(err) => sign_up_refused(language, err.code.as_str()),
    }
}

pub(super) async fn newsletter_submit(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let email = fields
        .get("email")
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    let source = fields
        .get("source")
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "site".to_string());
    let Some(page) = newsletter_answer(
        &api,
        tenant.as_ref(),
        &headers,
        move |ctx, theme, language| {
            Box::pin(async move {
                match xlarge_module_website::newsletter::subscribe(
                    &ctx, &email, &source, &theme.1, language,
                )
                .await
                {
                    Ok(xlarge_module_website::newsletter::Asked::Already(_)) => {
                        Some(xlarge_module_website::draw::newsletter_done(
                            &theme.0,
                            language,
                            "website.newsletter.already",
                        ))
                    }
                    Ok(_) => Some(xlarge_module_website::draw::newsletter_done(
                        &theme.0,
                        language,
                        "website.newsletter.asked",
                    )),
                    Err(_) => None,
                }
            })
        },
    )
    .await
    else {
        return missing_page(&headers);
    };
    document(StatusCode::OK, HTML, page)
}

pub(super) async fn newsletter_confirm_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Query(query): Query<LinkQuery>,
) -> Response {
    newsletter_gate(
        &api,
        &headers,
        tenant.as_ref(),
        &query.t,
        "/newsletter/confirm",
        "website.newsletter.confirm_title",
        "website.newsletter.confirm_button",
    )
    .await
}

pub(super) async fn newsletter_stop_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Query(query): Query<LinkQuery>,
) -> Response {
    newsletter_gate(
        &api,
        &headers,
        tenant.as_ref(),
        &query.t,
        "/newsletter/stop",
        "website.newsletter.stop_title",
        "website.newsletter.stop_button",
    )
    .await
}

pub(super) async fn newsletter_confirm(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    newsletter_post(
        &api,
        &headers,
        tenant.as_ref(),
        fields.get("t").map(String::as_str).unwrap_or(""),
        "website.newsletter.confirmed",
        true,
    )
    .await
}

pub(super) async fn newsletter_stop(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    newsletter_post(
        &api,
        &headers,
        tenant.as_ref(),
        fields.get("t").map(String::as_str).unwrap_or(""),
        "website.newsletter.stopped",
        false,
    )
    .await
}

async fn newsletter_gate(
    api: &Api,
    headers: &HeaderMap,
    tenant: Option<&Extension<TenantId>>,
    token: &str,
    action: &'static str,
    title: &'static str,
    button: &'static str,
) -> Response {
    if token.is_empty() {
        return missing_page(headers);
    }
    let Some(page) = newsletter_answer(api, tenant, headers, move |_ctx, theme, language| {
        let token = token.to_string();
        Box::pin(async move {
            Some(xlarge_module_website::draw::newsletter_gate(
                &theme.0, language, action, &token, title, button,
            ))
        })
    })
    .await
    else {
        return missing_page(headers);
    };
    document(StatusCode::OK, HTML, page)
}

async fn newsletter_post(
    api: &Api,
    headers: &HeaderMap,
    tenant: Option<&Extension<TenantId>>,
    token: &str,
    done: &'static str,
    confirming: bool,
) -> Response {
    let token = token.to_string();
    let Some(page) = newsletter_answer(api, tenant, headers, move |ctx, theme, language| {
        let token = token.clone();
        Box::pin(async move {
            let wrote = if confirming {
                xlarge_module_website::newsletter::confirm(&ctx, &token)
                    .await
                    .is_ok()
            } else {
                // Consent taken back is heard, read-only or not.
                let ctx = ctx.still_writing_in("website");
                xlarge_module_website::newsletter::stop(&ctx, &token)
                    .await
                    .is_ok()
            };
            wrote.then(|| xlarge_module_website::draw::newsletter_done(&theme.0, language, done))
        })
    })
    .await
    else {
        return missing_page(headers);
    };
    document(StatusCode::OK, HTML, page)
}

async fn newsletter_answer<F, Fut>(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    draw: F,
) -> Option<String>
where
    F: FnOnce(xlarge_platform::context::Ctx, (String, String), &'static str) -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    let base = feed_origin(headers)?;
    let tenant = &tenant?.0;
    let ctx = xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.as_str())
        .await
        .ok()?;
    let theme = xlarge_module_website::shop::theme(ctx.handle())
        .await
        .unwrap_or_else(|_| "default".into());
    let language = language_of(headers);
    draw(ctx, (theme, base), language).await
}

pub(super) async fn collect_submit(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let point = fields.get("point").map(|text| text.trim().to_string());
    let order = fields
        .get("order")
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    let Some(point) = point.filter(|text| !text.is_empty()) else {
        return missing_page(&headers);
    };
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(&headers);
    };
    let Some(item) = xlarge_module_website::shop::offering(&handle, &slug)
        .await
        .ok()
        .flatten()
    else {
        return missing_page(&headers);
    };
    if xlarge_module_website::collect::choose(&handle, &item.id, &point, &order)
        .await
        .is_err()
    {
        return missing_page(&headers);
    }
    let path = format!("/shop/{slug}");
    let page = match shop_page(
        &api,
        Some(tenant),
        &headers,
        Some(slug),
        Some(point.as_str()),
        &order,
        &[],
        "",
        presented_cookie(&headers),
    )
    .await
    {
        Ok(page) => page,
        Err(refused) => return refused,
    };
    let button = chat_button(&api, Some(tenant), &path, &headers).await;
    document_recent(page.html, page.recent, &button)
}
