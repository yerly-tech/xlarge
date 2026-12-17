//! The website's inquiry form (spec 091): a page of its own at
//! `/form/inquiry` on a workspace's address, drawn here as plain HTML with no
//! script, for a business to put on its own website in an `iframe`, or to
//! post a plain HTML form to.
//!
//! What a visitor sends becomes a lead in the pipeline's first stage, and the
//! managers are told. Nothing is answered where the workspace has no leads or
//! its owner has not switched the form on: the address is one nobody serves.
//! One caller sends at most ten an hour (counted here, by caller and
//! workspace), the workspace takes two hundred a day (counted in the
//! statement that keeps one), and a field a person never sees, filled in,
//! keeps nothing. A refusal answers the same page with a sentence.
//!
//! The words are the module's, in the language the visitor's browser asks
//! for where the module has it; the sentence above the button is the
//! owner's, as they wrote it.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use axum::Router;
use axum::extract::{ConnectInfo, Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Utc};
use xlarge_module_crm::model::{Form as Settings, Inquiry};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;

/// How many messages one caller may send to one workspace in an hour.
pub const PER_CALLER_PER_HOUR: usize = 10;

/// The field a person never sees and a program fills in.
pub const UNSEEN: &str = "website";

static SENT: LazyLock<Mutex<HashMap<String, Vec<DateTime<Utc>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn fits(key: String, now: DateTime<Utc>) -> bool {
    let mut sent = SENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let seen = sent.entry(key).or_default();
    seen.retain(|at| *at > now - chrono::Duration::hours(1));
    if seen.len() >= PER_CALLER_PER_HOUR {
        return false;
    }
    seen.push(now);
    true
}

/// The server, and the operator's legal pages when they named them.
#[derive(Clone)]
struct Shown {
    api: crate::http::Api,
    legal: Option<String>,
}

pub fn router(api: crate::http::Api) -> Router {
    let door = api.door();
    let shown = Shown {
        legal: api.legal.clone(),
        api,
    };
    Router::new()
        .route("/form/inquiry", get(page).post(send))
        .route_layer(axum::middleware::from_fn_with_state(
            door,
            xlarge_door::workspaces::one_turn_each,
        ))
        .with_state(shown)
}

/// The workspace the host names, as its machine, where it has leads and
/// the form is switched on.
async fn here(api: &crate::http::Api, headers: &HeaderMap) -> Option<(String, Ctx, Settings)> {
    let tenant = match api.served.workspace_of(headers) {
        Ok(tenant) => tenant,
        Err(_) => {
            let tenant = crate::site::tenant_of(api, headers).await?;
            if !crate::site::still_there(api, &tenant).await {
                return None;
            }
            tenant
        }
    };
    let live = xlarge_platform::entitlement::live(&api.db, tenant.as_str())
        .await
        .ok()?;
    if !live.iter().any(|module| module == "crm") {
        return None;
    }
    let ctx = Ctx::system(&api.db, &api.files, tenant.as_str())
        .await
        .ok()?;
    let settings = xlarge_module_crm::pipeline::form(ctx.handle()).await.ok()?;
    settings
        .open
        .then(|| (tenant.as_str().to_string(), ctx, settings))
}

fn nobody() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

/// The language the browser asks for, of the registry's (spec 210): the
/// platform's `negotiate` over `Accept-Language` alone, as a page a browser
/// opens carries no client header.
fn language_of(headers: &HeaderMap) -> String {
    xlarge_platform::i18n::negotiate_browser(headers)
        .tag
        .clone()
}

/// The module's words in the language the browser asks for first, of the
/// three it has.
fn words(headers: &HeaderMap) -> HashMap<String, String> {
    toml::from_str(xlarge_module_crm::dictionary(&language_of(headers))).unwrap_or_default()
}

/// The privacy notice, beside the button, when the operator named the pages.
fn privacy_link(headers: &HeaderMap, legal: Option<&str>) -> Option<(String, String)> {
    let base = legal?;
    Some((
        format!("{}/privacy/", base.trim_end_matches('/')),
        xlarge_platform::i18n::say(&language_of(headers), "demo.legal.privacy", &[]),
    ))
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The page: the owner's sentence, the fields asked, and a sentence when
/// there is one to say. The privacy notice sits beside the button when the
/// operator named the pages. No box is added for it.
/// Hidden fields for a campaign link: source, medium and campaign.
/// A value that would be refused is left off the page.
/// The sum this server asks. A new puzzle each time the page is drawn, so a
/// spent token is not shown again. No script, and no host but this one.
fn captcha_fields(language: &str) -> String {
    let puzzle = xlarge_module_website::captcha::issue();
    let ask = escaped(&xlarge_module_website::draw::captcha_question(
        language,
        puzzle.left,
        puzzle.right,
    ));
    format!(
        "<label>{ask}<input name=\"captcha\" inputmode=\"numeric\" autocomplete=\"off\" required></label>\
         <input type=\"hidden\" name=\"captcha_token\" value=\"{}\">",
        escaped(&puzzle.token)
    )
}

fn campaign_fields(sent: &HashMap<String, String>) -> String {
    ["utm_source", "utm_medium", "utm_campaign"]
        .into_iter()
        .filter_map(|name| {
            let value = sent.get(name)?.trim();
            if value.is_empty() || value.chars().count() > 80 || value.chars().any(char::is_control)
            {
                return None;
            }
            Some(format!(
                "<input type=\"hidden\" name=\"{name}\" value=\"{}\">",
                escaped(value)
            ))
        })
        .collect()
}

fn drawn(
    words: &HashMap<String, String>,
    settings: &Settings,
    said: Option<&str>,
    notice: Option<&(String, String)>,
    lang: &str,
    campaign: &str,
) -> String {
    let word = |key: &str| {
        escaped(
            words
                .get(&format!("crm.form.{key}"))
                .map_or(key, String::as_str),
        )
    };
    let field = |name: &str, kind: &str, required: bool| {
        format!(
            "<label>{label}<input name=\"{name}\" type=\"{kind}\"{required}></label>",
            label = word(name),
            required = if required { " required" } else { "" },
        )
    };
    let mut fields = vec![field("name", "text", true), field("email", "email", true)];
    if settings.ask_phone {
        fields.push(field("phone", "tel", false));
    }
    if settings.ask_company {
        fields.push(field("company", "text", false));
    }
    if settings.ask_message {
        fields.push(format!(
            "<label>{}<textarea name=\"message\" rows=\"5\"></textarea></label>",
            word("message")
        ));
    }
    // The place is optional. The labels are the website's, so a visitor's
    // country is not a CRM word.
    for name in ["country", "city", "province"] {
        let label = escaped(&xlarge_module_website::draw::word(
            lang,
            &format!("website.form.{name}"),
        ));
        fields.push(format!(
            "<label>{label}<input name=\"{name}\" type=\"text\"></label>"
        ));
    }
    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{heading}</title><style>\
         body{{font-family:system-ui,sans-serif;margin:0;padding:16px;color:#1f2937;background:#fff}}\
         form{{display:grid;gap:12px;max-width:480px}}label{{display:grid;gap:4px;font-size:14px}}\
         input,textarea{{font:inherit;padding:8px;border:1px solid #9ca3af;border-radius:6px}}\
         button{{font:inherit;padding:10px;border:0;border-radius:6px;background:#1d4ed8;color:#fff}}\
         .send{{display:flex;flex-wrap:wrap;align-items:center;gap:12px}}\
         .send button{{flex-shrink:0}}.send a{{flex-basis:100%}}\
         .unseen{{position:absolute;left:-10000px}}p.said{{font-weight:600}}</style></head><body>\
         <h1>{heading}</h1>{said}<form method=\"post\" action=\"/form/inquiry\">{fields}{campaign}\
         <label class=\"unseen\" aria-hidden=\"true\">{unseen}<input name=\"{unseen}\" tabindex=\"-1\" autocomplete=\"off\"></label>\
         {captcha}{sentence}{send}</form></body></html>",
        lang = escaped(lang),
        heading = word("heading"),
        said = said
            .map(|text| format!("<p class=\"said\" role=\"status\">{}</p>", escaped(text)))
            .unwrap_or_default(),
        fields = fields.join(""),
        campaign = campaign,
        unseen = UNSEEN,
        captcha = captcha_fields(lang),
        sentence = settings
            .sentence
            .as_deref()
            .map(|text| format!("<p>{}</p>", escaped(text)))
            .unwrap_or_default(),
        send = match notice {
            Some((href, label)) => format!(
                "<div class=\"send\"><button type=\"submit\">{send}</button>\
                 <a href=\"{href}\" target=\"_blank\" rel=\"noopener\">{label}</a></div>",
                href = escaped(href),
                label = escaped(label),
                send = word("send"),
            ),
            None => format!("<button type=\"submit\">{}</button>", word("send")),
        },
    )
}

fn html(status: StatusCode, body: String) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response()
}

/// `GET /form/inquiry`: the page, where the form is switched on.
async fn page(
    State(shown): State<Shown>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let Some((_, _, settings)) = here(&shown.api, &headers).await else {
        return nobody();
    };
    let notice = privacy_link(&headers, shown.legal.as_deref());
    let campaign = campaign_fields(&query);
    html(
        StatusCode::OK,
        drawn(
            &words(&headers),
            &settings,
            None,
            notice.as_ref(),
            &language_of(&headers),
            &campaign,
        ),
    )
}

/// Offer the lead to a reseller where this workspace has dealers. A miss
/// still thanks the visitor: the lead is already kept.
async fn offer_the_lead(ctx: &Ctx, lead: &str, sent: &HashMap<String, String>) {
    let Ok(live) = xlarge_platform::entitlement::live(ctx.db(), ctx.tenant().as_str()).await else {
        return;
    };
    if !live.contains("dealers") {
        return;
    }
    let text = |name: &str| {
        sent.get(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    if let Err(err) = xlarge_module_dealers::assign::by_place(
        ctx.handle(),
        lead,
        text("country"),
        text("city"),
        text("province"),
    )
    .await
        && !matches!(
            err.code.as_str(),
            "dealers.no_reseller" | "dealers.bad_place" | "dealers.no_lead" | "dealers.too_long"
        )
    {
        tracing::warn!(code = %err.code, "a website lead was kept and not offered");
    }
}

/// `POST /form/inquiry`: what a visitor sent, kept as a lead, or the page
/// again with a sentence and nothing kept.
async fn send(
    State(shown): State<Shown>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<std::net::SocketAddr>>>,
    Form(sent): Form<HashMap<String, String>>,
) -> Response {
    let Some((tenant, ctx, settings)) = here(&shown.api, &headers).await else {
        return nobody();
    };
    let words = words(&headers);
    let lang = language_of(&headers);
    let notice = privacy_link(&headers, shown.legal.as_deref());
    let said = |key: &str| {
        words
            .get(&format!("crm.{key}"))
            .cloned()
            .unwrap_or_else(|| key.to_string())
    };
    let campaign = campaign_fields(&sent);
    let again = |status: StatusCode, key: &str| {
        html(
            status,
            drawn(
                &words,
                &settings,
                Some(&said(key)),
                notice.as_ref(),
                &lang,
                &campaign,
            ),
        )
    };
    // A trial that left CRM read-only keeps no inquiry, and the visitor is
    // asked to try again later; the page itself still opens.
    if ctx.refuse_read_only("crm", "crm.inquiry").is_err() {
        return again(StatusCode::SERVICE_UNAVAILABLE, "form.not_now");
    }
    if sent
        .get(UNSEEN)
        .is_some_and(|value| !value.trim().is_empty())
    {
        return again(StatusCode::OK, "form.not_now");
    }
    if !xlarge_module_website::captcha::accepts(
        sent.get("captcha_token").map(String::as_str).unwrap_or(""),
        sent.get("captcha").map(String::as_str).unwrap_or(""),
    ) {
        let sentence = xlarge_module_website::draw::word(&lang, "website.captcha.wrong");
        return html(
            StatusCode::BAD_REQUEST,
            drawn(
                &words,
                &settings,
                Some(&sentence),
                notice.as_ref(),
                &lang,
                &campaign,
            ),
        );
    }
    let caller = xlarge_door::http::caller(
        shown.api.client_header.as_ref(),
        &headers,
        peer.map(|axum::Extension(ConnectInfo(at))| at),
    )
    .await;
    if !fits(format!("{tenant}:{caller}"), shown.api.db.clock().now()) {
        return again(StatusCode::TOO_MANY_REQUESTS, "form.not_now");
    }
    let text = |name: &str| sent.get(name).cloned();
    let kept: Result<Option<String>> = xlarge_module_crm::pipeline::inquiry(
        &ctx,
        Inquiry {
            name: text("name").unwrap_or_default(),
            email: text("email").unwrap_or_default(),
            phone: text("phone").filter(|_| settings.ask_phone),
            company: text("company").filter(|_| settings.ask_company),
            message: text("message").filter(|_| settings.ask_message),
            source: text("utm_source"),
            medium: text("utm_medium"),
            campaign: text("utm_campaign"),
        },
    )
    .await;
    match kept {
        Ok(Some(id)) => {
            offer_the_lead(&ctx, &id, &sent).await;
            html(
                StatusCode::OK,
                drawn(
                    &words,
                    &settings,
                    Some(&said("form.thanks")),
                    notice.as_ref(),
                    &lang,
                    &campaign,
                ),
            )
        }
        Ok(None) => again(StatusCode::OK, "form.not_now"),
        Err(err) if err.code == "crm.form_name" || err.code == "crm.form_email" => {
            again(StatusCode::BAD_REQUEST, &err.code["crm.".len()..])
        }
        Err(err) if err.code == "phone.not_a_number" => html(
            StatusCode::BAD_REQUEST,
            drawn(
                &words,
                &settings,
                Some(&xlarge_platform::i18n::say(
                    &lang,
                    "phone.not_a_number",
                    &[],
                )),
                notice.as_ref(),
                &lang,
                &campaign,
            ),
        ),
        Err(err) if err.code == "crm.form_full" => {
            again(StatusCode::TOO_MANY_REQUESTS, "form.not_now")
        }
        Err(err) => {
            tracing::warn!(code = %err.code, "an inquiry from the website was not kept");
            again(StatusCode::OK, "form.not_now")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this page answered for each `Accept-Language` before the
    /// platform's `negotiate` (spec 210 step 1); the move keeps every answer.
    #[test]
    fn the_inquiry_form_s_language_answers_what_it_answered_before() {
        let cases: [(Option<&str>, &str); 14] = [
            (None, "en"),
            (Some(""), "en"),
            (Some("tr"), "tr"),
            (Some("TR"), "tr"),
            (Some(" de "), "de"),
            (Some("tr-TR,tr;q=0.9,en-US;q=0.8,en;q=0.7"), "tr"),
            (Some("de-DE,de;q=0.9,en;q=0.8"), "de"),
            (Some("de-CH"), "de"),
            (Some("en-GB,en;q=0.9"), "en"),
            (Some("fr-FR,fr;q=0.9,de;q=0.8"), "de"),
            (Some("fr"), "en"),
            (Some("pt-BR,pt;q=0.9"), "en"),
            (Some("*"), "en"),
            (Some("zz, tr"), "tr"),
        ];
        for (asked, answered) in cases {
            let mut headers = HeaderMap::new();
            if let Some(asked) = asked {
                headers.insert(
                    axum::http::header::ACCEPT_LANGUAGE,
                    asked.parse().expect("a header value"),
                );
            }
            assert_eq!(language_of(&headers), answered, "{asked:?}");
        }
    }
}
