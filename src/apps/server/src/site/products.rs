//! One product, its terms, a category, its card, the product feed and the wishlist.

use super::*;

/// One published product, as HTML. A draft is the same 404 as a missing page.
pub(super) async fn shop_item(
    State(api): State<Api>,
    Path(slug): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let query = address_query(&uri);
    let chosen = chosen_attributes(query);
    let page = match shop_page(
        &api,
        tenant.as_ref(),
        &headers,
        Some(slug),
        None,
        "",
        &chosen,
        query,
        presented_cookie(&headers),
    )
    .await
    {
        Ok(page) => page,
        Err(refused) => return refused,
    };
    let button = chat_button(&api, tenant.as_ref(), uri.path(), &headers).await;
    document_recent(page.html, page.recent, &button)
}

/// The merchant's terms, exactly as they were saved. An empty shop says so.
pub(super) async fn shop_terms(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(&headers);
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(&headers);
    };
    let text = xlarge_module_website::cart::published_terms(&handle)
        .await
        .ok()
        .flatten();
    let theme = xlarge_module_website::shop::theme(&handle)
        .await
        .unwrap_or_else(|_| "default".into());
    let html =
        xlarge_module_website::draw::terms_page(&theme, language_of(&headers), text.as_deref());
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}

/// One category, the products under it, and the crumbs back to the shop.
pub(super) async fn shop_category(
    State(api): State<Api>,
    Path(slug): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(&headers);
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(&headers);
    };
    let Ok(Some(page)) = xlarge_module_website::shop::browse_category(&handle, &slug).await else {
        return missing_page(&headers);
    };
    let Some(tender) = tender_of(&api, &tenant.0).await else {
        return unread_page(&headers);
    };
    let Ok(prices) = xlarge_module_website::shop::shown_prices(&handle, &page.items, &tender).await
    else {
        return missing_page(&headers);
    };
    let (view, sort) = xlarge_module_website::shop::catalogue_choice(address_query(&uri));
    let (items, prices) = xlarge_module_website::shop::order_catalogue(page.items, prices, sort);
    let Ok(bases) = xlarge_module_website::shop::base_units(&handle, &items, &prices).await else {
        return missing_page(&headers);
    };
    let theme = xlarge_module_website::shop::theme(&handle)
        .await
        .unwrap_or_else(|_| "default".into());
    let path = format!("/shop/category/{slug}");
    let html = xlarge_module_website::draw::catalogue_page(
        &theme,
        language_of(&headers),
        &xlarge_module_website::draw::CataloguePage {
            title: &page.name,
            crumbs: &page.crumbs,
            items: &items,
            filters: &[],
            prices: &prices,
            bases: &bases,
            tree: &[],
            view,
            sort,
            path: &path,
            attributes: &[],
            tender: &tender,
            detail: false,
        },
    );
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}

pub(super) const SVG: &str = "image/svg+xml; charset=utf-8";

pub(super) async fn shop_card(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, _, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    match xlarge_module_website::card::for_listing(&handle, &slug, language).await {
        Ok(body) => document(StatusCode::OK, SVG, body),
        Err(_) => missing_page(&headers),
    }
}

pub(super) async fn shop_feed_xml(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    shop_feed(&api, tenant.as_ref(), &headers, true).await
}

pub(super) async fn shop_feed_csv(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    shop_feed(&api, tenant.as_ref(), &headers, false).await
}

async fn shop_feed(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    xml: bool,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(headers);
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(headers);
    };
    let Some(origin) = feed_origin(headers) else {
        return missing_page(headers);
    };
    let counted = xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str())
        .await
        .map(|ctx| ctx.workspace_has("stock"))
        .unwrap_or(false);
    let Some(tender) = tender_of(api, &tenant.0).await else {
        return unread_page(headers);
    };
    let body = if xml {
        xlarge_module_website::feed::xml(&handle, &origin, counted, &tender).await
    } else {
        xlarge_module_website::feed::csv(&handle, &origin, counted, &tender).await
    };
    match body {
        Ok(text) if xml => document(StatusCode::OK, "application/xml; charset=utf-8", text),
        Ok(text) => document(StatusCode::OK, "text/csv; charset=utf-8", text),
        Err(_) => missing_page(headers),
    }
}

pub(super) fn feed_origin(headers: &HeaderMap) -> Option<String> {
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|host| !host.is_empty() && !host.contains(['/', ' ', '\\']))?;
    // A proved public host stays https. Loopback and `*.localhost` are the
    // machine the visitor is already on, and a confirm link has to open there.
    let name = host.split(':').next().unwrap_or(host);
    let scheme = if name == "localhost" || name == "127.0.0.1" || name.ends_with(".localhost") {
        "http"
    } else {
        "https"
    };
    Some(format!("{scheme}://{host}"))
}

/// A portal session's customer, or nothing. A staff token is nothing here.
pub(super) async fn portal_subject(
    handle: &xlarge_platform::db::Handle,
    token: &str,
) -> Option<String> {
    let principal = xlarge_platform::identity::authenticate(handle, token)
        .await
        .ok()?;
    let subject = principal.portal?;
    if subject.trim().is_empty() {
        None
    } else {
        Some(subject)
    }
}

/// The button on a product, only when the request already showed a portal token.
pub(super) async fn wish_mark(
    handle: &xlarge_platform::db::Handle,
    headers: &HeaderMap,
    listing_id: &str,
) -> Option<xlarge_module_website::draw::WishMark> {
    let token = presented_token(headers, None)?;
    let subject = portal_subject(handle, &token).await?;
    let saved = xlarge_module_website::wish::holds(handle, &subject, listing_id)
        .await
        .unwrap_or(false);
    Some(xlarge_module_website::draw::WishMark {
        session: token,
        saved,
    })
}

pub(super) async fn wish_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some(page) = wish_html(&api, tenant.as_ref(), &headers, None).await else {
        return missing_page(&headers);
    };
    document(StatusCode::OK, HTML, page)
}

pub(super) async fn wish_submit(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let Some(page) = wish_html(&api, tenant.as_ref(), &headers, Some(&fields)).await else {
        return missing_page(&headers);
    };
    document(StatusCode::OK, HTML, page)
}

/// The wishlist, after an optional keep or leave. No portal token is a 404.
async fn wish_html(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    fields: Option<&HashMap<String, String>>,
) -> Option<String> {
    let tenant = &tenant?.0;
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    let token = presented_token(headers, fields)?;
    let subject = portal_subject(&handle, &token).await?;
    if let Some(fields) = fields {
        let slug = fields.get("slug").map(|text| text.trim()).unwrap_or("");
        if slug.is_empty() {
            return None;
        }
        let item = xlarge_module_website::shop::offering(&handle, slug)
            .await
            .ok()??;
        let intent = fields.get("intent").map(String::as_str).unwrap_or("keep");
        let written = if intent == "away" {
            xlarge_module_website::wish::drop_one(&handle, &subject, &item.id).await
        } else if intent == "keep" {
            xlarge_module_website::wish::add(&handle, &subject, &item.id).await
        } else if intent == "tell" {
            xlarge_module_website::wish::ask_to_be_told(&handle, &subject, &item.id).await
        } else {
            return None;
        };
        written.ok()?;
    }
    let items = xlarge_module_website::wish::list(&handle, &subject)
        .await
        .ok()?;
    let theme = xlarge_module_website::shop::theme(&handle)
        .await
        .unwrap_or_else(|_| "default".into());
    let language = language_of(headers);
    Some(xlarge_module_website::draw::wish_list(
        &theme, language, &items, &token,
    ))
}
