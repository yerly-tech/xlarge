//! Events: tickets, the events index, exhibitors and booths.

use super::*;
use xlarge_platform::context::Ctx;

/// These pages call the events module directly, including booth bookings.
async fn event_visitor(
    api: &Api,
    tenant: Option<Extension<TenantId>>,
    headers: &HeaderMap,
) -> Result<Ctx, Response> {
    let tenant = tenant.ok_or_else(|| missing_page(headers))?;
    let visitor = Ctx::stranger(&api.db, &api.files, tenant.0.as_str())
        .await
        .map_err(|_| unread_page(headers))?;
    if !visitor.workspace_has("company_events") {
        return Err(missing_page(headers));
    }
    Ok(visitor)
}

/// The ticket itself, opened by its code. A code that is not one is a 404.
pub(super) async fn event_ticket(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(code): Path<String>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(&headers);
    };
    let Ok(visitor) = Ctx::stranger(&api.db, &api.files, tenant.0.as_str()).await else {
        return unread_page(&headers);
    };
    match visitor.workspace_keeps_records("company_events").await {
        Ok(true) => {}
        Ok(false) => return missing_page(&headers),
        Err(_) => return unread_page(&headers),
    }
    let Ok(pass) = xlarge_module_website::tickets::pass(visitor.handle(), &code).await else {
        return missing_page(&headers);
    };
    let Some(pass) = pass else {
        return missing_page(&headers);
    };
    let theme = xlarge_module_website::shop::theme(visitor.handle())
        .await
        .unwrap_or_else(|_| "default".into());
    let html = xlarge_module_website::tickets::pass_html(&theme, language_of(&headers), &pass);
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}

/// Announced events that have not ended (spec 190): date, place, seats left
/// and a link to each event's page.
pub(super) async fn events_index(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let visitor = match event_visitor(&api, tenant, &headers).await {
        Ok(visitor) => visitor,
        Err(page) => return page,
    };
    let Ok(rows) = xlarge_module_company_events::published::upcoming(visitor.handle()).await else {
        return missing_page(&headers);
    };
    let html = xlarge_module_company_events::published::list_html(language_of(&headers), &rows);
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}

/// The exhibitors of one event (spec 190): each name links to its page.
pub(super) async fn exhibitors_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(id): Path<String>,
) -> Response {
    let visitor = match event_visitor(&api, tenant, &headers).await {
        Ok(visitor) => visitor,
        Err(page) => return page,
    };
    let Ok(page) = xlarge_module_company_events::published::index(visitor.handle(), &id).await
    else {
        return missing_page(&headers);
    };
    let Some(page) = page else {
        return missing_page(&headers);
    };
    let html = xlarge_module_company_events::published::index_html(language_of(&headers), &page);
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}

/// One exhibitor: description, website and booth (spec 190).
pub(super) async fn exhibitor_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path((id, sponsor)): Path<(String, String)>,
) -> Response {
    let visitor = match event_visitor(&api, tenant, &headers).await {
        Ok(visitor) => visitor,
        Err(page) => return page,
    };
    let Ok(page) =
        xlarge_module_company_events::published::card(visitor.handle(), &id, &sponsor).await
    else {
        return missing_page(&headers);
    };
    let Some(page) = page else {
        return missing_page(&headers);
    };
    let html = xlarge_module_company_events::published::card_html(language_of(&headers), &page);
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}

/// The booths of one event (spec 190). A free one is booked on this page.
pub(super) async fn booths_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(id): Path<String>,
) -> Response {
    booths_at(&api, headers, tenant, HashMap::new(), id).await
}

pub(super) async fn booths_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(id): Path<String>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    booths_at(&api, headers, tenant, fields, id).await
}

async fn booths_at(
    api: &Api,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    fields: HashMap<String, String>,
    id: String,
) -> Response {
    let visitor = match event_visitor(api, tenant, &headers).await {
        Ok(visitor) => visitor,
        Err(page) => return page,
    };
    let mut notice: Option<String> = None;
    let mut pay_url = None;
    let mut pay_note = None;
    if text_field(&fields, "booth").is_some() {
        let mut payer = iyzico_payer(&fields);
        if let Some(payer) = payer.as_mut() {
            if payer.email.is_empty() {
                payer.email = text_field(&fields, "email").unwrap_or_default();
            }
            if payer.ip.is_empty() {
                payer.ip = "0.0.0.0".into();
            }
            if payer.id.is_empty() {
                payer.id = "booth".into();
            }
        }
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("localhost");
        let ask = xlarge_module_company_events::published::BookAsk {
            name: text_field(&fields, "name").unwrap_or_default(),
            email: text_field(&fields, "email").unwrap_or_default(),
            provider: text_field(&fields, "provider").unwrap_or_default(),
            payer,
            callback: Some(format!("https://{host}/events/{id}/booths")),
        };
        let booth = text_field(&fields, "booth").unwrap_or_default();
        match Ctx::system(&api.db, &api.files, visitor.tenant().as_str()).await {
            Ok(ctx) => match xlarge_module_company_events::published::book(&ctx, &booth, ask).await
            {
                Ok(done) => {
                    pay_url = done.page_url;
                    pay_note = done.pay_note;
                    notice = Some(
                        if done.state == "booked" {
                            "company_events.booths.done"
                        } else {
                            "company_events.booths.pending"
                        }
                        .to_string(),
                    );
                }
                Err(err) if err.is_read_only() => {
                    notice = Some("company_events.booths.no_payment".to_string());
                }
                Err(err) => notice = Some(err.code),
            },
            Err(_) => notice = Some("company_events.booths.no_payment".to_string()),
        }
    }
    let Ok(page) = xlarge_module_company_events::published::listed(&visitor, &id).await else {
        return missing_page(&headers);
    };
    let Some(mut page) = page else {
        return missing_page(&headers);
    };
    page.page_url = pay_url;
    page.pay_note = pay_note;
    let html = xlarge_module_company_events::published::booths_html(
        language_of(&headers),
        &page,
        notice.as_deref(),
    );
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}

/// One event on the workspace site: the tickets on sale, and a registration.
pub(super) async fn event_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(id): Path<String>,
) -> Response {
    event_at(&api, headers, tenant, HashMap::new(), id).await
}

pub(super) async fn event_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(id): Path<String>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    event_at(&api, headers, tenant, fields, id).await
}

/// A refusal as a visitor reads it: nothing is on sale where the seller's
/// apps are read-only.
fn ticket_notice(err: xlarge_platform::error::AppError) -> String {
    if err.is_read_only() {
        return "website.event.closed".to_string();
    }
    err.code
}

async fn event_at(
    api: &Api,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    fields: HashMap<String, String>,
    id: String,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(visitor) = Ctx::stranger(&api.db, &api.files, tenant.0.as_str()).await else {
        return unread_page(&headers);
    };
    // Read before a form is acted on: what cannot be shown is not sold.
    let Some(tender) = tender_of(api, &tenant.0).await else {
        return unread_page(&headers);
    };
    let mut notice = None;
    let mut outcome = None;
    let posted = text_field(&fields, "name").is_some()
        || text_field(&fields, "email").is_some()
        || text_field(&fields, "ticket").is_some()
        || text_field(&fields, "provider").is_some();
    // A return visit is a GET, with no form, and it does not register or
    // confirm. A paid ticket is confirmed only when the payment is done.
    // `quizSession` is the quiz after a session, not a ticket.
    if let Some(session) = text_field(&fields, "quizSession") {
        let name = text_field(&fields, "name").unwrap_or_default();
        let email = text_field(&fields, "email").unwrap_or_default();
        notice = Some(
            match xlarge_module_website::tickets::count_in(&visitor, &id, &session, &name, &email)
                .await
            {
                Ok(()) => "website.event.counted".to_string(),
                Err(err) => quiz_notice(&err.code),
            },
        );
    } else if posted {
        let sign_up = xlarge_module_website::tickets::SignUp {
            ticket: text_field(&fields, "ticket").unwrap_or_default(),
            name: text_field(&fields, "name").unwrap_or_default(),
            email: text_field(&fields, "email").unwrap_or_default(),
        };
        match Ctx::system(&api.db, &api.files, tenant.0.as_str()).await {
            Ok(ctx) => {
                let ask = xlarge_module_website::tickets::PayAsk {
                    provider: text_field(&fields, "provider").unwrap_or_default(),
                    payer: iyzico_payer(&fields),
                    callback: Some(format!(
                        "https://{}/events/{id}",
                        headers
                            .get(axum::http::header::HOST)
                            .and_then(|value| value.to_str().ok())
                            .unwrap_or("localhost")
                    )),
                };
                match xlarge_module_website::tickets::submit(&ctx, &id, sign_up, ask).await {
                    Ok(done) => outcome = Some(done),
                    Err(err) => notice = Some(ticket_notice(err)),
                }
            }
            Err(_) => match xlarge_module_website::tickets::sign_up(&visitor, &id, sign_up).await {
                Ok(done) => outcome = Some(done),
                Err(err) => notice = Some(ticket_notice(err)),
            },
        }
    }
    let zone = xlarge_platform::tenant::get(&api.db, tenant.0.as_str())
        .await
        .map_or_else(|_| "UTC".to_string(), |workspace| workspace.timezone);
    let Ok(page) = xlarge_module_website::tickets::load(&visitor, &id).await else {
        return missing_page(&headers);
    };
    let Some(mut page) = page else {
        return missing_page(&headers);
    };
    page.zone = zone;
    page.places = tender.places;
    let theme = xlarge_module_website::shop::theme(visitor.handle())
        .await
        .unwrap_or_else(|_| "default".into());
    let html = xlarge_module_website::tickets::html(
        &theme,
        language_of(&headers),
        &page,
        &tender.code,
        outcome.as_ref(),
        notice.as_deref(),
    );
    document(StatusCode::OK, "text/html; charset=utf-8", html)
}
