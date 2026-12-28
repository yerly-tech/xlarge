//! A campaign mail's withdrawal link (spec 123): a page of its own at
//! `/mail/unsubscribe?t=…` on a workspace's address, drawn here as plain
//! HTML with no script.
//!
//! Opening the link only shows a button, since mail programs open links to
//! look at them; pressing it records that the address the mail went to no
//! longer consents, from that day. Nothing is answered where the workspace
//! has no campaigns. A link that names nothing says so, and says nothing
//! of whom it would have named.
//!
//! The words are the module's, in the language the browser asks for where
//! the module has it.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use xlarge_door::http::Api;
use xlarge_platform::context::Ctx;

pub fn router(api: Api) -> Router {
    Router::new()
        .route("/mail/unsubscribe", get(page).post(withdraw))
        .route("/mail/open", get(opened))
        .route("/mail/click", get(clicked))
        .route_layer(axum::middleware::from_fn_with_state(
            api.clone(),
            xlarge_door::workspaces::one_turn_each,
        ))
        .with_state(api)
}

/// The workspace the host names, as its machine, where it has campaigns.
async fn here(api: &Api, headers: &HeaderMap) -> Option<Ctx> {
    let tenant = api.served.workspace_of(headers).ok()?;
    let live = xlarge_platform::entitlement::live(&api.db, tenant.as_str())
        .await
        .ok()?;
    if !live.iter().any(|module| module == "campaigns") {
        return None;
    }
    Ctx::system(&api.db, &api.files, tenant.as_str()).await.ok()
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
    toml::from_str(xlarge_module_campaigns::dictionary(&language_of(headers))).unwrap_or_default()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The page: a sentence, and the button while there is one to press.
fn drawn(words: &HashMap<String, String>, lang: &str, said: &str, token: Option<&str>) -> String {
    let word = |key: &str| {
        escaped(
            words
                .get(&format!("campaigns.unsubscribe.{key}"))
                .map_or(key, String::as_str),
        )
    };
    let button = token
        .map(|token| {
            format!(
                "<form method=\"post\" action=\"/mail/unsubscribe\">\
                 <input type=\"hidden\" name=\"t\" value=\"{token}\">\
                 <button type=\"submit\">{button}</button></form>",
                token = escaped(token),
                button = word("button"),
            )
        })
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\">\
         <title>{heading}</title><style>\
         body{{font-family:system-ui,sans-serif;margin:0;padding:16px;color:#1f2937;background:#fff}}\
         main{{max-width:480px}}\
         button{{font:inherit;padding:10px 16px;border:0;border-radius:6px;background:#1d4ed8;color:#fff}}\
         </style></head><body><main>\
         <h1>{heading}</h1><p role=\"status\">{said}</p>{button}</main></body></html>",
        lang = escaped(lang),
        heading = word("title"),
        said = word(said),
    )
}

fn html(status: StatusCode, body: String) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

fn token_of(sent: &HashMap<String, String>) -> Option<String> {
    sent.get("t")
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty() && token.len() <= 200)
}

/// `GET /mail/unsubscribe?t=…`: the button, nothing recorded yet.
async fn page(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    if here(&api, &headers).await.is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let words = words(&headers);
    let lang = language_of(&headers);
    match token_of(&asked) {
        Some(token) => html(StatusCode::OK, drawn(&words, &lang, "ask", Some(&token))),
        None => html(StatusCode::NOT_FOUND, drawn(&words, &lang, "unknown", None)),
    }
}

/// A one-pixel transparent GIF for an opened campaign mail.
const PIXEL: &[u8] = &[
    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
];

fn pixel() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/gif"),
            (header::CACHE_CONTROL, "no-store, no-cache, must-revalidate"),
        ],
        PIXEL,
    )
        .into_response()
}

/// `GET /mail/open?t=…`: one open recorded, once a recipient, and the pixel
/// the mail program asked for. An unknown or old token is still a pixel.
async fn opened(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    let Some(ctx) = here(&api, &headers).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(token) = token_of(&asked) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match xlarge_module_campaigns::sending::opened(ctx.handle(), &token).await {
        Ok(_) => pixel(),
        // Not counted while campaigns are read-only, and still a pixel.
        Err(err) if err.is_read_only() => pixel(),
        Err(err) => {
            tracing::warn!(code = %err.code, "an open of campaign mail was not kept");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

/// `GET /mail/click?t=…&l=…`: one click recorded, once a recipient, then the
/// address the campaign really holds. A link this campaign does not name is
/// not followed.
async fn clicked(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    let Some(ctx) = here(&api, &headers).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (Some(token), Some(link)) = (token_of(&asked), asked.get("l")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match xlarge_module_campaigns::sending::clicked(ctx.handle(), &token, link).await {
        Ok(Some(url)) => match Response::builder()
            .status(StatusCode::FOUND)
            .header(header::LOCATION, url)
            .header(header::CACHE_CONTROL, "no-store")
            .body(axum::body::Body::empty())
        {
            Ok(response) => response,
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        },
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => {
            tracing::warn!(code = %err.code, "a click of campaign mail was not kept");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

/// `POST /mail/unsubscribe`: the withdrawal recorded, from today.
async fn withdraw(
    State(api): State<Api>,
    headers: HeaderMap,
    Form(sent): Form<HashMap<String, String>>,
) -> Response {
    let Some(ctx) = here(&api, &headers).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let words = words(&headers);
    let lang = language_of(&headers);
    let Some(token) = token_of(&sent) else {
        return html(StatusCode::NOT_FOUND, drawn(&words, &lang, "unknown", None));
    };
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    // A person who takes their consent back is heard, read-only or not.
    let ctx = ctx.still_writing_in("campaigns");
    match xlarge_module_campaigns::sending::withdraw_by_token(ctx.handle(), &token, &today).await {
        Ok(true) => html(StatusCode::OK, drawn(&words, &lang, "done", None)),
        Ok(false) => html(StatusCode::NOT_FOUND, drawn(&words, &lang, "unknown", None)),
        Err(err) => {
            tracing::warn!(code = %err.code, "a withdrawal from campaign mail was not kept");
            html(
                StatusCode::SERVICE_UNAVAILABLE,
                drawn(&words, &lang, "ask", Some(&token)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this page answered for each `Accept-Language` before the
    /// platform's `negotiate` (spec 210 step 1); the move keeps every answer.
    #[test]
    fn the_unsubscribe_page_s_language_answers_what_it_answered_before() {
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

    /// A reader's page says which language its words are in (WCAG 3.1.1).
    #[test]
    fn the_page_says_the_language_of_its_words() {
        let words = HashMap::new();
        let german = drawn(&words, "de", "ask", Some("t"));
        assert!(german.contains("<html lang=\"de\">"), "{german}");
        let turkish = drawn(&words, "tr", "done", None);
        assert!(turkish.contains("<html lang=\"tr\">"), "{turkish}");
    }
}
