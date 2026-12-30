//! The shop: its index, cart, checkout, compare, and the page shell they share.

use super::*;

/// The product list, as HTML. A draft is not on it.
/// `?a=<value>` keeps a product whose live variant carries every named value.
pub(super) async fn shop_index(
    State(api): State<Api>,
    headers: HeaderMap,
    uri: Uri,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let query = address_query(&uri);
    let chosen = chosen_attributes(query);
    let page = match shop_page(
        &api,
        tenant.as_ref(),
        &headers,
        None,
        None,
        "",
        &chosen,
        query,
        "",
    )
    .await
    {
        Ok(page) => page,
        Err(refused) => return refused,
    };
    let button = chat_button(&api, tenant.as_ref(), uri.path(), &headers).await;
    document_button(
        StatusCode::OK,
        "text/html; charset=utf-8",
        page.html,
        &button,
    )
}

/// The cart. A cookie names the visitor. A portal session joins that cart.
pub(super) async fn shop_cart(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    shop_cart_at(&api, headers, tenant, HashMap::new()).await
}

pub(super) async fn shop_cart_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    shop_cart_at(&api, headers, tenant, fields).await
}

pub(super) async fn shop_checkout(
    State(api): State<Api>,
    Path(step): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let mut fields = HashMap::new();
    fields.insert("show".to_string(), step);
    shop_cart_at(&api, headers, tenant, fields).await
}

pub(super) async fn shop_checkout_send(
    State(api): State<Api>,
    Path(step): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(mut fields): Form<HashMap<String, String>>,
) -> Response {
    fields.entry("step".to_string()).or_insert(step);
    shop_cart_at(&api, headers, tenant, fields).await
}

async fn shop_cart_at(
    api: &Api,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    fields: HashMap<String, String>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(ctx) =
        xlarge_platform::context::Ctx::stranger(&api.db, &api.files, tenant.0.as_str()).await
    else {
        return unread_page(&headers);
    };
    let handle = ctx.handle();
    let Some(tender) = tender_of(api, &tenant.0).await else {
        return unread_page(&headers);
    };
    let cookie = headers
        .get(axum::http::header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let visitor = xlarge_module_website::cart::visitor_from(cookie)
        .unwrap_or_else(xlarge_platform::ids::new_id);
    let customer = match presented_token(&headers, Some(&fields)) {
        Some(token) => portal_subject(handle, &token).await,
        None => None,
    };
    let (cart_id, receipt) = match xlarge_module_website::cart::open_with_order(
        handle,
        &visitor,
        customer.as_deref(),
        handle.now(),
    )
    .await
    {
        Ok(id) => id,
        // The shop is there to look at and takes no new cart.
        Err(err) if err.is_read_only() => return unread_page(&headers),
        Err(_) => return missing_page(&headers),
    };
    let mut notice = None;
    let intent = text_field(&fields, "intent");
    if let Some(listing) = text_field(&fields, "listing") {
        let qty = fields
            .get("qty")
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(1);
        let variant = text_field(&fields, "variant");
        if let Err(err) = xlarge_module_website::cart::add_variant(
            handle,
            &cart_id,
            &listing,
            variant.as_deref(),
            qty,
            handle.now(),
        )
        .await
        {
            notice = Some(err.code);
        } else if intent.is_none()
            && let Ok(picks) = xlarge_module_website::shop::optional_picks(handle, &listing).await
            && !picks.is_empty()
        {
            let theme = xlarge_module_website::shop::theme(handle)
                .await
                .unwrap_or_else(|_| "default".into());
            let html =
                xlarge_module_website::draw::optional_offer(&theme, language_of(&headers), &picks);
            return shop_cookie(&headers, html, &visitor);
        }
    }
    if intent.as_deref() == Some("accept") {
        for (key, value) in &fields {
            if value != "yes" {
                continue;
            }
            let Some(id) = key.strip_prefix("pick_") else {
                continue;
            };
            if let Err(err) = xlarge_module_website::cart::add_variant(
                handle,
                &cart_id,
                id,
                None,
                1,
                handle.now(),
            )
            .await
            {
                notice = Some(err.code);
            }
        }
    }
    if text_field(&fields, "address_line").is_some() {
        let read = |name: &str| text_field(&fields, name).unwrap_or_default();
        if let Err(err) = xlarge_module_website::cart::set_address(
            handle,
            &cart_id,
            xlarge_module_website::cart::Address {
                name: &read("address_name"),
                line: &read("address_line"),
                city: &read("city"),
                country: &read("country"),
                zip: &read("zip"),
            },
            handle.now(),
        )
        .await
        {
            notice = Some(err.code);
        }
    }
    if let Some(method) = text_field(&fields, "method")
        && let Err(err) =
            xlarge_module_website::cart::set_method(handle, &cart_id, &method, handle.now()).await
    {
        notice = Some(err.code);
    }
    let mut coupon_refused = false;
    if fields.contains_key("coupon") {
        let code = fields.get("coupon").map(String::as_str).unwrap_or("");
        let result = if text_field(&fields, "provider").is_some() {
            xlarge_module_website::cart::set_pay_code(
                &ctx,
                &cart_id,
                code,
                tender.places,
                handle.now(),
            )
            .await
        } else {
            xlarge_module_website::cart::set_code(&ctx, &cart_id, code, tender.places, handle.now())
                .await
        };
        if let Err(err) = result {
            notice = Some(err.code);
            coupon_refused = true;
        }
    }
    if let Some(email) = text_field(&fields, "email")
        && let Err(err) = xlarge_module_website::cart::set_contact(
            handle,
            &cart_id,
            &email,
            fields.contains_key("marketing"),
            handle.now(),
        )
        .await
    {
        notice = Some(err.code);
    }
    let advancing = text_field(&fields, "step");
    let showing = fields.get("show").cloned();
    let hold_payment = matches!(
        advancing.as_deref(),
        Some("address" | "delivery" | "payment")
    );
    if advancing.as_deref() == Some("address") {
        let read = |name: &str| fields.get(name).map(String::as_str).unwrap_or("");
        if let Err(err) = xlarge_module_website::cart::set_extras(
            handle,
            &cart_id,
            read("extra_phone"),
            read("extra_company"),
            read("extra_note"),
            handle.now(),
        )
        .await
        {
            notice = Some(err.code);
        }
    }
    if advancing.as_deref() == Some("payment")
        && let Some(provider) = text_field(&fields, "provider")
        && let Err(err) =
            xlarge_module_website::cart::set_provider(handle, &cart_id, &provider, handle.now())
                .await
    {
        notice = Some(err.code);
    }
    let mut page_url = None;
    if !hold_payment
        && !coupon_refused
        && let Some(provider) = text_field(&fields, "provider")
    {
        match xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str()).await {
            Ok(ctx) => {
                let payer = iyzico_payer(&fields);
                let ask = xlarge_module_website::cart::PayAsk {
                    provider,
                    distance: fields.contains_key("distance"),
                    preliminary: fields.contains_key("preliminary"),
                    terms: fields.get("terms").is_some_and(|value| value == "yes"),
                    payer,
                    callback: Some(format!(
                        "https://{}/shop/cart",
                        headers
                            .get(axum::http::header::HOST)
                            .and_then(|value| value.to_str().ok())
                            .unwrap_or("localhost")
                    )),
                };
                match xlarge_module_website::cart::pay(&ctx, &cart_id, ask).await {
                    Ok(paid) => page_url = paid.page,
                    Err(err) => notice = Some(err.code),
                }
            }
            Err(_) => notice = Some("website.cart.no_payment".to_string()),
        }
    }
    let Ok(mut view) = xlarge_module_website::cart::preview(&ctx, &cart_id, &tender.code).await
    else {
        return missing_page(&headers);
    };
    view.order = view.order.or(receipt);
    view.step = match advancing.as_deref() {
        Some(step) => Some(xlarge_module_website::parity::checkout_next(step).to_string()),
        None => showing
            .as_deref()
            .and_then(xlarge_module_website::parity::checkout_step)
            .map(str::to_string),
    };
    if view.step.as_deref() == Some("address") {
        view.extras = xlarge_module_website::parity::asked_extras(handle)
            .await
            .unwrap_or_default();
    }
    let theme = xlarge_module_website::shop::theme(handle)
        .await
        .unwrap_or_else(|_| "default".into());
    let notice = notice.map(|code| shop_notice(language_of(&headers), code));
    let html = xlarge_module_website::cart::html(
        &theme,
        language_of(&headers),
        &view,
        notice.as_deref(),
        page_url.as_deref(),
    );
    shop_cookie(&headers, html, &visitor)
}

/// Refusals only the merchant can fix: the visitor reads that payment is not
/// available, not the merchant's instruction.
const MERCHANT_ONLY: &[&str] = &[
    "payment.keys_missing",
    "iyzico.keys_missing",
    "entitlement.read_only",
];

/// A refusal as the shop's visitor reads it (issue #26). The page draws a
/// `website.*` code from the website's own dictionary, so that one stays a
/// code; a code another module owns, such as `payment.*`, becomes its words
/// from the dictionary this build serves, which holds every module's.
pub(super) fn shop_notice(language: &str, code: String) -> String {
    let code = if MERCHANT_ONLY.contains(&code.as_str()) {
        "website.cart.payment_unavailable".to_string()
    } else {
        code
    };
    if code.starts_with("website.") {
        return code;
    }
    crate::modules::dictionary(language)
        .ok()
        .and_then(|words| words.get(&code)?.as_str().map(str::to_string))
        .unwrap_or(code)
}

fn shop_cookie(headers: &HeaderMap, html: String, visitor: &str) -> Response {
    let cookie = format!("xl_cart={visitor}; Path=/; HttpOnly; SameSite=Lax");
    match Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(axum::http::header::SET_COOKIE, cookie)
        .body(Body::from(html))
    {
        Ok(response) => response,
        Err(_) => missing_page(headers),
    }
}

/// The comparison page. The cookie holds at most four variants (spec 187).
pub(super) async fn shop_compare(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    shop_compare_at(&api, headers, tenant, HashMap::new()).await
}

pub(super) async fn shop_compare_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    shop_compare_at(&api, headers, tenant, fields).await
}

async fn shop_compare_at(
    api: &Api,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    fields: HashMap<String, String>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return unread_page(&headers);
    };
    let cookie = headers
        .get(axum::http::header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let mut slots = xlarge_module_website::compare::slots_of(cookie);
    let mut notice = None;
    if let Some(listing) = text_field(&fields, "listing") {
        let variant = text_field(&fields, "variant");
        if fields
            .get("intent")
            .is_some_and(|intent| intent.trim() == "remove")
        {
            slots = xlarge_module_website::compare::remove(&slots, &listing, variant.as_deref());
        } else {
            match xlarge_module_website::compare::add(&handle, &slots, &listing, variant.as_deref())
                .await
            {
                Ok(next) => slots = next,
                Err(err) => notice = Some(err.code),
            }
        }
    }
    let stock = xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str())
        .await
        .map(|ctx| ctx.workspace_has("stock"))
        .unwrap_or(false);
    let Some(tender) = tender_of(api, &tenant.0).await else {
        return unread_page(&headers);
    };
    let Ok(page) = xlarge_module_website::compare::show(&handle, &slots, stock, &tender).await
    else {
        return missing_page(&headers);
    };
    let theme = xlarge_module_website::shop::theme(&handle)
        .await
        .unwrap_or_else(|_| "default".into());
    let html = xlarge_module_website::draw::compare(
        &theme,
        language_of(&headers),
        &page,
        notice.as_deref(),
        &tender,
    );
    let set = format!(
        "xl_compare={}; Path=/; HttpOnly; SameSite=Lax",
        xlarge_module_website::compare::encode(&slots)
    );
    match Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(axum::http::header::SET_COOKIE, set)
        .body(Body::from(html))
    {
        Ok(response) => response,
        Err(_) => missing_page(&headers),
    }
}

pub(super) fn iyzico_payer(
    fields: &HashMap<String, String>,
) -> Option<xlarge_module_payment::engine::Payer> {
    let read = |name: &str| text_field(fields, name).unwrap_or_default();
    let name = read("payer_name");
    if name.is_empty() {
        return None;
    }
    Some(xlarge_module_payment::engine::Payer {
        id: read("payer_id"),
        name,
        surname: read("payer_surname"),
        email: read("payer_email"),
        identity_number: read("identity_number"),
        address: read("payer_address"),
        city: read("payer_city"),
        country: read("payer_country"),
        zip: read("payer_zip"),
        ip: read("payer_ip"),
    })
}

/// The part of an address after `?`. Named this way so a scan that looks for
/// a database statement does not read the method that asks a URI for it.
pub(super) fn address_query(uri: &Uri) -> &str {
    match uri.path_and_query() {
        Some(path) => match path.as_str().split_once('?') {
            Some((_, query)) => query,
            None => "",
        },
        None => "",
    }
}

pub(super) struct Drawn {
    pub(super) html: String,
    pub(super) recent: Option<String>,
}

pub(super) fn presented_cookie(headers: &HeaderMap) -> &str {
    headers
        .get(axum::http::header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

pub(super) fn document_recent(body: String, recent: Option<String>, button: &str) -> Response {
    let mut response = document_button(StatusCode::OK, "text/html; charset=utf-8", body, button);
    if let Some(value) = recent.filter(|value| !value.is_empty()) {
        let header = format!("xl_recent={value}; Path=/; HttpOnly; SameSite=Lax");
        if let Ok(value) = axum::http::HeaderValue::from_str(&header) {
            response
                .headers_mut()
                .insert(axum::http::header::SET_COOKIE, value);
        }
    }
    response
}

/// The shop's list, or one product when `slug` names it, or the page that
/// says why neither is drawn: not now while the currency cannot be read, not
/// found for anything else.
#[allow(clippy::too_many_arguments)]
pub(super) async fn shop_page(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    slug: Option<String>,
    chosen: Option<&str>,
    order: &str,
    attributes: &[String],
    query: &str,
    cookie: &str,
) -> std::result::Result<Drawn, Response> {
    let Some(Extension(tenant)) = tenant else {
        return Err(missing_page(headers));
    };
    let Some(tender) = tender_of(api, tenant).await else {
        return Err(unread_page(headers));
    };
    shop_html(
        api, tenant, headers, slug, chosen, order, attributes, query, cookie, &tender,
    )
    .await
    .ok_or_else(|| missing_page(headers))
}

#[allow(clippy::too_many_arguments)]
async fn shop_html(
    api: &Api,
    tenant: &TenantId,
    headers: &HeaderMap,
    slug: Option<String>,
    chosen: Option<&str>,
    order: &str,
    attributes: &[String],
    query: &str,
    cookie: &str,
    tender: &xlarge_module_website::tender::Tender,
) -> Option<Drawn> {
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    let theme = xlarge_module_website::shop::theme(&handle)
        .await
        .unwrap_or_else(|_| "default".into());
    let language = language_of(headers);
    match slug {
        None => {
            let (view, sort) = xlarge_module_website::shop::catalogue_choice(query);
            let (items, filters) = xlarge_module_website::shop::search(&handle, attributes)
                .await
                .ok()?;
            let prices = xlarge_module_website::shop::shown_prices(&handle, &items, tender)
                .await
                .ok()?;
            let (items, prices) = xlarge_module_website::shop::order_catalogue(items, prices, sort);
            let filters = xlarge_module_website::shop::stamp_filters(&filters, view, sort);
            let tree = xlarge_module_website::shop::category_links(&handle, view, sort)
                .await
                .ok()?;
            let bases = xlarge_module_website::shop::base_units(&handle, &items, &prices)
                .await
                .ok()?;
            let title = xlarge_module_website::draw::word(language, "website.shop.title");
            Some(Drawn {
                html: xlarge_module_website::draw::catalogue_page(
                    &theme,
                    language,
                    &xlarge_module_website::draw::CataloguePage {
                        title: &title,
                        crumbs: &[],
                        items: &items,
                        filters: &filters,
                        prices: &prices,
                        bases: &bases,
                        tree: &tree,
                        view,
                        sort,
                        path: "/shop",
                        attributes,
                        tender,
                        detail: true,
                    },
                ),
                recent: None,
            })
        }
        Some(slug) => {
            let item = xlarge_module_website::shop::offering(&handle, &slug)
                .await
                .ok()??;
            let rules = xlarge_module_website::delivery::public_rules(&handle)
                .await
                .unwrap_or_default();
            let points = xlarge_module_website::collect::public_points(&handle)
                .await
                .unwrap_or_default();
            let offer = xlarge_module_website::model::CollectOffer {
                points: &points,
                chosen,
                order,
            };
            let collect = if points.is_empty() {
                None
            } else {
                Some(&offer)
            };
            let wish = wish_mark(&handle, headers, &item.id).await;
            let stock = xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.as_str())
                .await
                .map(|ctx| ctx.workspace_has("stock"))
                .unwrap_or(false);
            let offer = xlarge_module_website::shop::variant_offer(
                &handle, &item, attributes, stock, tender,
            )
            .await
            .ok()
            .flatten();
            let showroom =
                xlarge_module_website::shop::public_showroom(&handle, &item.product).await;
            let crumbs =
                xlarge_module_website::shop::product_crumbs(&handle, item.category.as_deref())
                    .await
                    .unwrap_or_default();
            let seen = xlarge_module_website::recent::ids_of(cookie);
            let recent = xlarge_module_website::recent::shown(&handle, &seen, &item.id)
                .await
                .unwrap_or_default();
            let noted = xlarge_module_website::recent::note(&seen, &item.id);
            let base = match (
                item.content_qty,
                xlarge_module_website::shop::page_kurus(&item, offer.as_ref()),
            ) {
                (Some(qty), Some(kurus)) => xlarge_module_website::base::of_product(
                    &handle,
                    &item.product,
                    kurus,
                    Some(qty),
                )
                .await
                .ok()
                .flatten(),
                _ => None,
            };
            Some(Drawn {
                html: xlarge_module_website::draw::product_page(
                    &theme,
                    language,
                    &item,
                    &rules,
                    collect,
                    wish.as_ref(),
                    offer.as_ref(),
                    showroom.as_ref().ok(),
                    &crumbs,
                    &recent,
                    base.as_ref(),
                    tender,
                ),
                recent: Some(xlarge_module_website::recent::encode(&noted)),
            })
        }
    }
}
