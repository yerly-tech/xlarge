//! Resellers, members, partners, references and the reseller portal leads.

use super::*;

#[derive(serde::Deserialize)]
pub(super) struct ResellerFilter {
    #[serde(default)]
    city: String,
}

/// Listed resellers, filtered by city when the query names one. No map.
pub(super) async fn resellers_index(
    State(api): State<Api>,
    Query(filter): Query<ResellerFilter>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(rows) = xlarge_module_dealers::directory::list(&handle, &filter.city).await else {
        return missing_page(&headers);
    };
    let shown: Vec<xlarge_module_website::draw::ResellerShown> = rows
        .iter()
        .map(|row| xlarge_module_website::draw::ResellerShown {
            id: row.id.as_str(),
            name: row.name.as_str(),
            city: row.city.as_deref().unwrap_or(""),
            tier: row.tier.as_str(),
        })
        .collect();
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_website::draw::reseller_list(&theme, language, &filter.city, &shown),
    )
}

/// One listed reseller. A card that is not listed is the same 404 as a
/// missing page.
pub(super) async fn reseller_one(
    State(api): State<Api>,
    Path(id): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(row) = xlarge_module_dealers::directory::one(&handle, &id).await else {
        return missing_page(&headers);
    };
    let shown = xlarge_module_website::draw::ResellerShown {
        id: row.id.as_str(),
        name: row.name.as_str(),
        city: row.city.as_deref().unwrap_or(""),
        tier: row.tier.as_str(),
    };
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_website::draw::reseller_page(&theme, language, &shown),
    )
}

fn showcase_word(language: &str, code: &str) -> String {
    escape(&xlarge_module_website::draw::word(language, code))
}

fn showcase_page(language: &str, title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title><style>body{{font-family:system-ui,sans-serif;max-width:44rem;\
         margin:0 auto;padding:1.5rem;color:#1c1917;background:#fafaf9;line-height:1.5}}\
         a{{color:#0f766e}}blockquote{{margin:1rem 0;padding:1rem;background:#fff;\
         border-left:4px solid #0f766e}}</style></head><body>{body}</body></html>",
        language = escape(language),
        title = title,
    )
}

/// The partners the workspace chose to show (spec 178, B18).
/// A member's public profile, only when that member turned it on.
pub(super) async fn member_page(
    State(api): State<Api>,
    Path(id): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, _theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(Some(member)) = xlarge_module_website::profile::open(&handle, &id).await else {
        return missing_page(&headers);
    };
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_website::profile::page(language, &member),
    )
}

pub(super) async fn public_partners(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, _theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(rows) = xlarge_module_website::showcase::public_partners(&handle).await else {
        return missing_page(&headers);
    };
    let title = showcase_word(language, "website.partners.title");
    let mut body = format!(
        "<h1>{title}</h1><p>{}</p><ul>",
        showcase_word(language, "website.partners.lead")
    );
    for partner in rows {
        body.push_str(&format!(
            "<li><a href=\"/partners/{slug}\">{name}</a></li>",
            slug = escape(&partner.slug),
            name = escape(&partner.name)
        ));
    }
    body.push_str("</ul>");
    // Customers the workspace marked public, grouped by partner level
    // (spec 191). A tenant without the table, or with nobody public, keeps
    // the showcase list above and adds nothing.
    if let Ok(groups) = xlarge_module_sales::published::partner_groups(&handle).await {
        let heading = xlarge_module_website::draw::word(language, "website.partners.by_level");
        body.push_str(&xlarge_module_sales::published::groups_html(
            &heading, &groups,
        ));
    }
    document(StatusCode::OK, HTML, showcase_page(language, &title, &body))
}

/// One public partner page. A partner the workspace did not publish is the
/// same 404 as a missing page.
pub(super) async fn public_partner(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, _theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(Some(partner)) = xlarge_module_website::showcase::public_partner(&handle, &slug).await
    else {
        return missing_page(&headers);
    };
    let mut body = format!("<h1>{}</h1>", escape(&partner.name));
    if let Some(description) = &partner.description {
        body.push_str(&format!(
            "<div>{}</div>",
            escape(description).replace('\n', "<br>")
        ));
    }
    if let Some(href) = partner.website.as_deref().and_then(public_href) {
        body.push_str(&format!(
            "<p><a href=\"{href}\" rel=\"noopener\">{label}</a></p>",
            label = showcase_word(language, "website.partners.visit"),
        ));
    }
    document(
        StatusCode::OK,
        HTML,
        showcase_page(language, &escape(&partner.name), &body),
    )
}

/// The customer references the workspace chose to show (spec 178, B19).
pub(super) async fn public_references(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, _theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(rows) = xlarge_module_website::showcase::public_references(&handle).await else {
        return missing_page(&headers);
    };
    let title = showcase_word(language, "website.references.title");
    let mut body = format!(
        "<h1>{title}</h1><p>{}</p>",
        showcase_word(language, "website.references.lead")
    );
    for reference in rows {
        body.push_str(&format!(
            "<blockquote><p>{quote}</p><footer>{name}</footer></blockquote>",
            quote = escape(&reference.quote),
            name = escape(&reference.name)
        ));
    }
    document(StatusCode::OK, HTML, showcase_page(language, &title, &body))
}

/// The reseller's leads. A stranger, or a customer who is not a dealer, is
/// not told the page exists.
pub(super) async fn portal_leads(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    portal_leads_page(&api, &headers, tenant.as_ref(), None).await
}

pub(super) async fn portal_leads_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    portal_leads_page(&api, &headers, tenant.as_ref(), Some(&fields)).await
}

async fn portal_leads_page(
    api: &Api,
    headers: &HeaderMap,
    tenant: Option<&Extension<TenantId>>,
    fields: Option<&HashMap<String, String>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(headers);
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(headers);
    };
    let Ok(live) = xlarge_platform::entitlement::live(&api.db, tenant.0.as_str()).await else {
        return missing_page(headers);
    };
    if !live.contains("dealers") {
        return missing_page(headers);
    }
    let Some(token) = presented_token(headers, fields) else {
        return missing_page(headers);
    };
    let Some(subject) = portal_subject(&handle, &token).await else {
        return missing_page(headers);
    };
    if xlarge_module_dealers::cards::get(&handle, &subject)
        .await
        .is_err()
    {
        return missing_page(headers);
    }
    if let Some(fields) = fields {
        let intent = fields.get("intent").map(String::as_str).unwrap_or("");
        if intent == "accept" || intent == "decline" {
            let lead = fields.get("lead").map(String::as_str).unwrap_or("");
            let version = fields
                .get("version")
                .and_then(|text| text.parse().ok())
                .unwrap_or(0);
            let _ = xlarge_module_dealers::assign::answer(
                &handle,
                &subject,
                lead,
                version,
                intent == "accept",
            )
            .await;
        }
    }
    let Ok(offers) = xlarge_module_dealers::assign::offers(&handle, &subject).await else {
        return missing_page(headers);
    };
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_dealers::assign::portal_page(language_of(headers), &token, &offers),
    )
}
