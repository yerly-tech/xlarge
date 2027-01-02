//! The public site (spec 179). A site host is answered here, never by the
//! signed-in app.

use axum::Router;

use axum::body::Body;

use std::collections::HashMap;

use axum::extract::{Extension, Form, Path, Query, Request, State};

use axum::http::{HeaderMap, Method, StatusCode, Uri};

use axum::middleware::Next;

use axum::response::{IntoResponse, Response};

use axum::routing::{get, post};

use tower::ServiceExt;

use xlarge_platform::context::for_a_visitor;
use xlarge_platform::db::TenantId;

use crate::http::Api;

use crate::workspaces::Served;

/// The signed-in app, and the site router a site host is sent to instead.
#[derive(Clone)]
pub(crate) struct Gate {
    pub(crate) api: Api,
    pub(crate) site: Router,
}

/// A request whose host names a site but no workspace is behind it: the site
/// router answers its ordinary 404, behind the site guard, and opens no
/// workspace database.
#[derive(Clone, Copy)]
struct NoSuchSite;

/// A site host is answered by [`router`]. Anything else continues into the
/// signed-in app. Runs first, because it is the last layer on the app router.
pub(crate) async fn only_the_site(
    gate: axum::extract::State<Gate>,
    request: Request,
    next: Next,
) -> Response {
    // A custom host lookup runs even before the door's health and
    // request deadlines. A loopback health probe has no site to resolve.
    if request.uri().path() == "/health"
        && matches!(
            host_name(request.headers()).as_deref(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        )
    {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    // Only the lookup is given up when the database is lost. What the request
    // asks for is the app's door's or the site's to answer.
    let found = gate
        .api
        .db
        .while_connected(site_of(&gate.api, &parts.headers))
        .await;
    let (tenant, answers_as_site) = match found {
        Err(err) => return crate::http::ApiError::from(err).into_response(),
        Ok(Some(Ok(tenant))) => (Some(tenant), true),
        Ok(Some(Err(missing))) => {
            parts.extensions.insert(missing);
            (None, true)
        }
        // A restaurant that is this server's only workspace has no site host.
        // The table QR and the counter kiosk are still its own (spec 178).
        Ok(None) => match guest_counter_on_its_own_server(&gate.api, parts.uri.path()) {
            Some(tenant) => (Some(tenant), true),
            None => (None, false),
        },
    };
    if !answers_as_site {
        return next.run(Request::from_parts(parts, body)).await;
    }
    if let Some(tenant) = tenant {
        parts.extensions.insert(tenant);
    }
    let request = Request::from_parts(parts, body);
    let mut response = match gate.site.clone().oneshot(request).await {
        Ok(response) => response,
        Err(err) => match err {},
    };
    // A published page names pictures and a live stream by any address its
    // writer gave, so it carries the site's policy, not the app's (S-03).
    response
        .extensions_mut()
        .insert(xlarge_door::http::PublishedSite);
    response
}

/// The workspace whose site this host is, or that the site's workspace is gone.
/// None is a host that is no site.
async fn site_of(
    api: &Api,
    headers: &HeaderMap,
) -> Option<std::result::Result<TenantId, NoSuchSite>> {
    let tenant = tenant_of(api, headers).await?;
    Some(if still_there(api, &tenant).await {
        Ok(tenant)
    } else {
        Err(NoSuchSite)
    })
}

/// The site's origin, as a link in a mail opens it: the host this request
/// named, https unless it is this machine.
pub(crate) fn origin_of(headers: &HeaderMap) -> Option<String> {
    feed_origin(headers)
}

/// What every visitor of a site loads alike: the same file for everybody,
/// never counted, so a page's typeface or script is not what runs out.
const SAME_FOR_EVERYBODY: &[&str] = &[
    "/robots.txt",
    "/fonts/site.woff2",
    "/edit/script.js",
    "/kiosk/script.js",
    "/chat/widget.js",
];

/// The site's router behind the door's limits, as the operator set them.
pub(crate) fn router(api: Api) -> Router {
    let limits = api.door().limits;
    limited(api, &limits)
}

/// The site's router behind these limits. The site is answered
/// outside the door's routes, so it carries a guard of its own: per caller,
/// by the address the door trusts, every request ordinary.
pub(crate) fn limited(api: Api, limits: &xlarge_door::Limits) -> Router {
    let guard = xlarge_door::guard::Guard::new(api.client_header.clone(), limits);
    let site = unlimited(api).layer(axum::middleware::from_fn(no_such_site));
    xlarge_door::guard::around_a_site(site, guard, SAME_FOR_EVERYBODY)
}

/// The site answer to a host that names no workspace. It runs after the
/// site guard, so these refusals are counted and limited like any other site
/// request, and before any handler, so nothing opens a database.
async fn no_such_site(request: Request, next: Next) -> Response {
    if request.extensions().get::<NoSuchSite>().is_some() {
        return missing_page(request.headers());
    }
    next.run(request).await
}

/// The site's own router. Every path it does not know is the same 404 page,
/// including the signed-in app's paths, so a site host cannot reach them.
fn unlimited(api: Api) -> Router {
    // The inquiry door is already a finished router. Apply this router's
    // state first, then merge, so both sides are the same kind of router.
    let inquiries = crate::inquiry_form::router(api.clone());
    let livechat = crate::livechat::router(api.clone());
    Router::new()
        .route("/sitemap.xml", get(sitemap))
        .route("/robots.txt", get(robots))
        .route("/fonts/site.woff2", get(font))
        .route("/api/site", get(site_json))
        .route("/api/page", get(home_json))
        .route("/api/page/{slug}", get(page_json))
        .route("/shop", get(shop_index))
        .route("/shop/wishes", get(wish_page).post(wish_submit))
        .route("/shop/feed.xml", get(shop_feed_xml))
        .route("/shop/feed.csv", get(shop_feed_csv))
        .route("/shop/cart", get(shop_cart).post(shop_cart_send))
        .route(
            "/shop/checkout/{step}",
            get(shop_checkout).post(shop_checkout_send),
        )
        .route("/cookies", post(cookies_send))
        .route("/shop/compare", get(shop_compare).post(shop_compare_send))
        .route("/shop/category/{slug}", get(shop_category))
        .route("/shop/terms", get(shop_terms))
        .route("/shop/{slug}/collect", post(collect_submit))
        .route("/shop/{slug}/card.svg", get(shop_card))
        .route("/shop/{slug}", get(shop_item))
        .route("/blog", get(blog_index))
        .route("/blog/{blog}/feed", get(blog_feed))
        .route("/blog/{blog}/atom", get(blog_atom))
        .route("/blog/{blog}", get(blog_posts))
        .route("/blog/{blog}/{post}/comment", post(blog_comment))
        .route("/blog/{blog}/{post}/card.svg", get(post_card))
        .route("/blog/{blog}/{post}", get(blog_post))
        .route("/forum", get(forum_index))
        .route("/forum/{forum}", get(forum_board).post(forum_ask))
        .route(
            "/forum/{forum}/{question}",
            get(forum_thread).post(forum_talk),
        )
        .route("/jobs", get(jobs_index))
        .route("/jobs/{slug}", get(jobs_one).post(jobs_apply))
        .route("/jobs/{slug}/apply", post(jobs_apply_file))
        .route("/learn", get(learn_index).post(learn_index_send))
        .route("/learn/{code}", get(learn_course).post(learn_course_send))
        // The public list (spec 190) and one event's tickets (spec 188).
        // The form posts back to the event. A return visit does not confirm
        // anything: only the posted form registers.
        .route("/events", get(events_index))
        .route("/events/ticket/{code}", get(event_ticket))
        .route("/events/{id}/booths", get(booths_page).post(booths_send))
        .route("/events/{id}/exhibitors/{sponsor}", get(exhibitor_page))
        .route("/events/{id}/exhibitors", get(exhibitors_page))
        .route("/events/{id}", get(event_page).post(event_send))
        .route("/verify/{code}", get(verify_page))
        .route("/certificate/{code}", get(verify_pdf))
        .route("/survey/{token}", get(survey_one).post(survey_send))
        .route("/resellers", get(resellers_index))
        .route("/resellers/{id}", get(reseller_one))
        .route("/portal/leads", get(portal_leads).post(portal_leads_send))
        .route("/partners", get(public_partners))
        .route("/partners/{slug}", get(public_partner))
        .route("/members/{id}", get(member_page))
        .route("/references", get(public_references))
        .route("/newsletter/subscribe", post(newsletter_submit))
        .route(
            "/account/sign-up",
            get(account_sign_up).post(account_sign_up_post),
        )
        .route(
            "/account/sign-up/confirm",
            get(account_sign_up_confirm_page).post(account_sign_up_confirm),
        )
        .route(
            "/newsletter/confirm",
            get(newsletter_confirm_page).post(newsletter_confirm),
        )
        .route(
            "/newsletter/stop",
            get(newsletter_stop_page).post(newsletter_stop),
        )
        // The editor's and the kiosk's scripts are files of their own, never
        // inline: every page's policy runs only scripts from this origin.
        .route("/edit/script.js", get(editor_script))
        .route("/edit/{id}", get(edit_page).post(edit_submit))
        // A restaurant table's QR opens its menu and takes the guest's order
        // without an account (spec 178, A52).
        .route("/menu/{token}", get(menu_page).post(menu_order))
        // The counter kiosk: the same menu, with no table (spec 178, pos_self_order).
        .route("/kiosk/script.js", get(kiosk_script))
        .route("/kiosk/{token}", get(kiosk_page).post(kiosk_submit))
        .fallback(missing)
        .with_state(api)
        .merge(inquiries)
        .merge(livechat)
}

/// The one typeface the themes name. Same file the web client serves, so a
/// site page never asks a font service. The bytes are the file, not a copy
/// kept beside this router.
const FONT: &[u8] = include_bytes!("../../web/public/fonts/InterVariable-latin.woff2");

async fn font() -> Response {
    match Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "font/woff2")
        .header(axum::http::header::CACHE_CONTROL, "public, max-age=86400")
        .body(Body::from(FONT))
    {
        Ok(response) => response,
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `/menu/{token}` and `/kiosk/{token}` on a server that serves one workspace.
/// A server of many keeps those pages on the site host only, so an app host
/// is not turned into a site.
fn guest_counter_on_its_own_server(api: &Api, path: &str) -> Option<TenantId> {
    let guest = path.starts_with("/menu/") || path.starts_with("/kiosk/");
    if !guest {
        return None;
    }
    match &api.served {
        Served::One(tenant) => Some(tenant.clone()),
        Served::ByHost { .. } => None,
    }
}

/// The workspace a site host names.
///
/// An address under the app's own domain is the signed-in app, even when a
/// custom-domain row names it. A subdomain of the site base is a site even
/// when that workspace has no site row yet. The bare site base is not a
/// site. A custom domain is a site only when its row says it is proved.
pub(crate) async fn tenant_of(api: &Api, headers: &HeaderMap) -> Option<TenantId> {
    if let Served::ByHost { .. } = &api.served
        && api.served.workspace_of(headers).is_ok()
    {
        return None;
    }
    if let Some(base) = &api.site_domain {
        let served = Served::ByHost {
            domain: base.clone(),
        };
        if let Ok(tenant) = served.workspace_of(headers) {
            return Some(tenant);
        }
        if host_name(headers).as_deref() == Some(base.as_str()) {
            return None;
        }
    }
    let host = host_name(headers)?;
    if let Served::ByHost { domain } = &api.served
        && host == *domain
    {
        return None;
    }
    xlarge_platform::site_host::workspace_of(&api.db, &host).await
}

/// Whether the platform still has this workspace and it has not been deleted.
///
/// A site host that names anything else is nobody: [`only_the_site`] gives it
/// the site 404 and opens no workspace database. A lookup that fails for any
/// other reason is read the same way, because a site page is not worth
/// answering from a register this server cannot read.
pub(crate) async fn still_there(api: &Api, tenant: &TenantId) -> bool {
    match xlarge_platform::tenant::get(&api.db, tenant.as_str()).await {
        Ok(record) => record
            .state()
            .is_ok_and(|state| state != xlarge_platform::tenant::State::Deleted),
        Err(_) => false,
    }
}

/// The host, without a port, in lower case. An address with no host names
/// no site.
fn host_name(headers: &HeaderMap) -> Option<String> {
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())?
        .trim()
        .to_ascii_lowercase();
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host.as_str(),
    };
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// The language the browser asks for, of the registry's (spec 210): the
/// platform's `negotiate` over `Accept-Language` alone, as a page a browser
/// opens carries no client header.
fn language_of(headers: &HeaderMap) -> &'static str {
    xlarge_platform::i18n::negotiate_browser(headers)
        .tag
        .as_str()
}

fn word(language: &str, code: &str) -> String {
    let text = match language {
        "tr" => include_str!("../i18n/tr.toml"),
        "de" => include_str!("../i18n/de.toml"),
        _ => include_str!("../i18n/en.toml"),
    };
    let table: toml::Table = toml::from_str(text).unwrap_or_default();
    table
        .get(code)
        .and_then(|value| value.as_str())
        .unwrap_or(code)
        .to_string()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A partner's own site is a link only when it is http or https. A
/// `javascript:` address, or any other scheme, is not drawn.
fn public_href(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return None;
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    Some(escape(trimmed))
}

fn text_field(fields: &HashMap<String, String>, name: &str) -> Option<String> {
    fields
        .get(name)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// Attribute values on a product address, `?a=id&a=id`.
///
/// One value is one choice. Axum's query extractor reads a single `a` as a
/// string and refuses a `Vec`, so the size link never reached the page
/// (spec 187). The ids are the unreserved letters a value's id is made of.
pub(crate) fn chosen_attributes(query: &str) -> Vec<String> {
    query
        .split('&')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            if key != "a" {
                return None;
            }
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_string())
        })
        .collect()
}

const HTML: &str = "text/html; charset=utf-8";

fn filled(fields: &HashMap<String, String>, key: &str) -> Option<String> {
    fields
        .get(key)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

async fn opened(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
) -> Option<(xlarge_platform::db::Handle, String, &'static str)> {
    let tenant = &tenant?.0;
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    let theme = xlarge_module_website::shop::theme(&handle)
        .await
        .unwrap_or_else(|_| "default".into());
    Some((handle, theme, language_of(headers)))
}

/// The workspace's own day when it counts stock, for a page that says what is
/// there. None when it does not.
async fn counting_day(api: &Api, tenant: &TenantId) -> Option<String> {
    let ctx = xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.as_str())
        .await
        .ok()?;
    ctx.workspace_has("stock").then(|| ctx.today().to_string())
}

/// The currency the workspace sells in. None when it cannot be read: the
/// caller then answers [`unread_page`] and publishes no price, since an
/// amount in a guessed currency would be believed.
async fn tender_of(api: &Api, tenant: &TenantId) -> Option<xlarge_module_website::tender::Tender> {
    let found = async {
        let workspace = xlarge_platform::tenant::get(&api.db, tenant.as_str()).await?;
        let handle = for_a_visitor(&api.db, tenant).await?;
        xlarge_module_website::tender::Tender::named(&handle, &workspace.base_currency).await
    };
    match found.await {
        Ok(tender) => Some(tender),
        Err(err) => {
            tracing::warn!(code = err.code, "the site could not read its currency");
            None
        }
    }
}

async fn page_at(api: &Api, tenant: Option<&Extension<TenantId>>, path: &str) -> Response {
    let Some(tenant) = tenant else {
        return json_missing();
    };
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return json_missing();
    };
    match xlarge_module_website::published::reading(&handle, path).await {
        Ok(Some(reading)) => json_of(&reading),
        _ => json_missing(),
    }
}

fn json_of(body: &impl serde::Serialize) -> Response {
    match serde_json::to_string(body) {
        Ok(text) => document(StatusCode::OK, "application/json; charset=utf-8", text),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn json_missing() -> Response {
    document(
        StatusCode::NOT_FOUND,
        "application/json; charset=utf-8",
        "{\"code\":\"website.not_found\"}".to_string(),
    )
}

async fn redirect_to(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    path: &str,
) -> Option<xlarge_module_website::model::Redirect> {
    let tenant = &tenant?.0;
    let handle = for_a_visitor(&api.db, tenant).await.ok()?;
    xlarge_module_website::published::redirect_of(&handle, path)
        .await
        .ok()
        .flatten()
}

fn document(status: StatusCode, content_type: &'static str, body: String) -> Response {
    document_button(status, content_type, body, "show")
}

fn document_button(
    status: StatusCode,
    content_type: &'static str,
    body: String,
    button: &str,
) -> Response {
    let body = with_chat_link(content_type, body, button);
    match Response::builder()
        .status(status)
        .header(axum::http::header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
    {
        Ok(response) => response,
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A chat link on HTML pages. The public page stays free of script; the
/// widget file is still served at `/chat/widget.js` for a page that asks.
/// `hide` draws no button. `open` marks the link so the pane opens.
/// `notify` adds the short line beside it. `show` is the plain link.
fn with_chat_link(content_type: &str, body: String, button: &str) -> String {
    if !content_type.starts_with("text/html")
        || !body.contains("</body>")
        || body.contains("href=\"/chat\"")
    {
        return body;
    }
    if button == "hide" {
        return body;
    }
    let language = if body.contains("lang=\"tr\"") {
        "tr"
    } else if body.contains("lang=\"de\"") {
        "de"
    } else {
        "en"
    };
    let label = escape(&xlarge_module_livechat::chat::word(
        language,
        "livechat.page.button",
    ));
    let open = if button == "open" {
        " data-open=\"1\""
    } else {
        ""
    };
    let note = if button == "notify" {
        format!(
            "<span>{}</span>",
            escape(&xlarge_module_livechat::chat::word(
                language,
                "livechat.page.notify",
            ))
        )
    } else {
        String::new()
    };
    let link = format!(
        "<a href=\"/chat\"{open} style=\"position:fixed;right:1rem;bottom:1rem\">{label}</a>{note}</body>"
    );
    body.replacen("</body>", &link, 1)
}

/// The button a published page draws. It is drawn only when live chat is on
/// for this workspace and the rules can be read. No rule shows it. A missing
/// module, a missing table, or a database that will not answer hides it:
/// the link would open a page that is not there.
async fn chat_button(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    path: &str,
    headers: &HeaderMap,
) -> String {
    let Some(tenant) = tenant else {
        return "hide".to_string();
    };
    let Ok(live) = xlarge_platform::entitlement::live(&api.db, tenant.0.as_str()).await else {
        return "hide".to_string();
    };
    if !live.iter().any(|module| module == "livechat") {
        return "hide".to_string();
    }
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return "hide".to_string();
    };
    let country = headers
        .get("x-country")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    xlarge_module_livechat::parity::button_for(&handle, path, country)
        .await
        .unwrap_or_else(|_| "hide".to_string())
}

fn missing_page(headers: &HeaderMap) -> Response {
    let language = language_of(headers);
    let title = escape(&word(language, "site.missing.title"));
    let body = escape(&word(language, "site.missing.body"));
    let html = format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1><p>{body}</p></body></html>"
    );
    document(StatusCode::NOT_FOUND, "text/html; charset=utf-8", html)
}

/// A page that shows prices, asked for while the workspace's currency cannot
/// be read. "Not now" rather than "not found", so that a visitor and a
/// feed's reader come back.
fn unread_page(headers: &HeaderMap) -> Response {
    let language = language_of(headers);
    let title = escape(&word(language, "site.unread.title"));
    let body = escape(&word(language, "site.unread.body"));
    let html = format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1><p>{body}</p></body></html>"
    );
    document(
        StatusCode::SERVICE_UNAVAILABLE,
        "text/html; charset=utf-8",
        html,
    )
}

mod account;
mod blog;
mod directory;
mod editor;
mod events;
mod forum;
mod jobs;
mod learn;
mod menu;
mod pages;
mod products;
mod shop;

use account::*;
use blog::*;
use directory::*;
use editor::*;
use events::*;
use forum::*;
use jobs::*;
use learn::*;
use menu::*;
use pages::*;
use products::*;
use shop::*;

#[cfg(test)]
mod tests;
