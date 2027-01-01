//! PayTR's public addresses on a workspace's own host (spec 185).
//!
//! `POST /pay/paytr/notice` is the one PayTR's server posts to when a payment
//! ends. No session: the host names the workspace, as it does for every page
//! here, and that is only where to look. The workspace's own key and salt
//! then decide: a notice signed by another store is refused, whatever address
//! it was sent to.
//!
//! PayTR posts again until it is answered with the two letters `OK` alone, so
//! that answer is given only once what it said is stored. Every other answer
//! has no body: the caller is not told what was wrong.
//!
//! `/pay/<link>` is the payer's page. It says where the payment stands from
//! the workspace's books, and asks for what PayTR asks for. PayTR's own page is
//! then a visit and not a frame: a frame would need the policy of our page
//! opened to PayTR and to every bank its card check may lead to, and a visit
//! needs nothing opened. The page has no script. The form is answered with a
//! page that goes on to PayTR by itself, because `form-action 'self'` holds a
//! form's redirect to this origin too.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use xlarge_module_payment::engine::{self, Buyer, PayPage, Standing, Told};
use xlarge_platform::cldr;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::AppError;
use xlarge_platform::money::Money;

use crate::http::Api;

/// Where PayTR's notice is posted: what the settings screen shows to copy.
pub(crate) const NOTICE_PATH: &str = xlarge_module_payment::settings::PAYTR_NOTICE_PATH;

/// The most a notice may weigh. PayTR's ten fields are a few hundred bytes.
const MOST_NOTICE: usize = 8 * 1024;

/// The most the payer's form may weigh: PayTR takes 580 characters of it.
const MOST_FORM: usize = 8 * 1024;

/// How often the waiting page asks again, in seconds.
const ASK_AGAIN: u32 = 10;

/// What the payer types: the field, what a browser fills it with, its kind and
/// PayTR's own length for it.
const FIELDS: [(&str, &str, &str, u32); 4] = [
    ("name", "name", "text", 60),
    ("email", "email", "email", 100),
    ("phone", "tel", "tel", 20),
    ("address", "street-address", "text", 400),
];

pub fn router(api: Api) -> Router {
    Router::new()
        .route(
            NOTICE_PATH,
            post(notice).layer(DefaultBodyLimit::max(MOST_NOTICE)),
        )
        .route(
            "/pay/{link}",
            get(page)
                .post(start)
                .layer(DefaultBodyLimit::max(MOST_FORM)),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            api.door(),
            xlarge_door::workspaces::one_turn_each,
        ))
        // Outside the turn: a burst is refused before a workspace is opened.
        .route_layer(axum::middleware::from_fn_with_state(api.clone(), counted))
        .with_state(api)
}

/// The burst guard the card callbacks have (`pay::admit`).
pub(crate) async fn counted(
    State(api): State<Api>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    request: Request,
    next: Next,
) -> Response {
    match crate::pay::admit(&api, request.headers(), crate::pay::peer_of(peer)).await {
        Ok(()) => next.run(request).await,
        Err(err) => crate::pay::limited(err),
    }
}

/// The workspace the host names, as its machine, where it takes payments.
pub(crate) async fn workspace(api: &Api, headers: &HeaderMap) -> Result<Option<Ctx>, AppError> {
    let Ok(tenant) = api.served.workspace_of(headers) else {
        return Ok(None);
    };
    let ctx = Ctx::system(&api.db, &api.files, tenant.as_str()).await?;
    Ok(ctx.workspace_has("payment").then_some(ctx))
}

async fn notice(
    State(api): State<Api>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    // Too heavy, or cut off on the way: its own words are not passed on.
    let body = match body {
        Ok(body) => body,
        Err(rejected) => return rejected.status().into_response(),
    };
    let ctx = match workspace(&api, &headers).await {
        Ok(Some(ctx)) => ctx,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(err) => return not_stored(&err),
    };
    // The customer has paid, whatever this workspace may write now: the payment
    // is kept, and one whose invoice is read-only waits for it (`unrecorded`).
    let ctx = ctx.still_writing_in("payment");
    match engine::paytr_told(&ctx, &body).await {
        Ok(told) => {
            if let Err(err) = note(&ctx, &told).await {
                tracing::error!(
                    action = "payment.paytr_notice",
                    tenant = ctx.tenant().as_str(),
                    error = %err,
                    order = %told.order,
                    "AUDIT NOT WRITTEN: a change was made and the chain does not say so"
                );
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], "OK").into_response()
        }
        Err(err) => not_stored(&err),
    }
}

/// A notice that was not stored: the reason to the log by its code alone, and
/// none to the caller. A fault of ours is told apart from a refusal only by
/// the status, so that an operator sees which it was.
fn not_stored(err: &AppError) -> Response {
    if err.status >= 500 || err.status == 429 {
        tracing::error!(code = %err.code, "a PayTR notice could not be stored");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    tracing::warn!(code = %err.code, "a PayTR notice was refused");
    StatusCode::BAD_REQUEST.into_response()
}

/// What PayTR said, in the workspace's own chain: the payment, the order and
/// the word. Written by the machine, once. The money is already in the books,
/// so a chain that cannot be written is said loudly and PayTR is not answered:
/// it says the same again, and every line still owed is written then, in the
/// order things happened.
async fn note(ctx: &Ctx, told: &Told) -> Result<(), AppError> {
    /// Two deliveries of one notice would both find its line missing.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    if engine::unnoted(ctx, &told.order).await?.is_empty() {
        return Ok(());
    }
    let _turn = ONE_AT_A_TIME.lock().await;
    for said in engine::unnoted(ctx, &told.order).await? {
        // Written before, by a server that stopped before it could say so.
        if told.said.as_str() == said || !in_the_chain(ctx, &told.order, &said).await? {
            crate::note_in_the_chain_by_the_machine(
                ctx.handle(),
                ctx.tenant().as_str(),
                "payment.paytr_notice",
                serde_json::json!({ "id": told.attempt.id, "order": told.order, "said": said }),
            )
            .await?;
        }
        engine::noted(ctx, &told.order, &said).await?;
    }
    Ok(())
}

async fn in_the_chain(ctx: &Ctx, order: &str, said: &str) -> Result<bool, AppError> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE seq FROM audit
             WHERE action = 'payment.paytr_notice' AND input.order = $order
                   AND input.said = $said LIMIT 1",
        )
        .bind(("order", order.to_string()))
        .bind(("said", said.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

fn language_of(headers: &HeaderMap) -> String {
    xlarge_platform::i18n::negotiate_browser(headers)
        .tag
        .clone()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// One of the module's words, as text a page may carry.
fn word(lang: &str, code: &str, params: &[(&str, &str)]) -> String {
    escaped(&said(lang, code, params))
}

fn said(lang: &str, code: &str, params: &[(&str, &str)]) -> String {
    xlarge_platform::i18n::say_from(xlarge_module_payment::dictionary, lang, code, params)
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

/// The page around `inside`, which is markup already. `head` is what a page
/// that moves on by itself adds.
fn drawn(lang: &str, head: &str, inside: &str) -> String {
    let title = word(lang, "payment.pay.title", &[]);
    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\">{head}<title>{title}</title><style>\
         body{{font-family:system-ui,sans-serif;margin:0;padding:16px;color:#1f2937;background:#fff;line-height:1.5}}\
         main{{max-width:480px;margin:0 auto}}\
         .sum{{font-size:1.75rem;font-weight:600;margin:0}}\
         .test{{padding:8px 12px;border:2px solid #92400e;border-radius:6px;color:#92400e}}\
         .wrong{{color:#b91c1c}}\
         label{{display:block;margin:12px 0 4px}}\
         input{{font:inherit;box-sizing:border-box;width:100%;padding:10px;border:1px solid #6b7280;border-radius:6px}}\
         button,.go{{display:inline-block;font:inherit;margin-top:16px;padding:12px 16px;border:0;border-radius:6px;background:#1d4ed8;color:#fff;text-decoration:none}}\
         </style></head><body><main><h1>{title}</h1>{inside}</main></body></html>",
        lang = escaped(lang),
    )
}

/// What is paid, to whom, and whether the store is a test's.
fn about(lang: &str, seller: &str, shown: &PayPage) -> String {
    let amount = xlarge_platform::money::Currency::parse(&shown.currency).map_or_else(
        |_| format!("{} {}", shown.amount, shown.currency),
        |currency| cldr::amount(lang, Money::new(shown.amount, currency), shown.places),
    );
    let test = if shown.test {
        format!(
            "<p class=\"test\"><strong>{}</strong></p>",
            word(lang, "payment.pay.test", &[])
        )
    } else {
        String::new()
    };
    format!(
        "{test}<p>{}<br>{}</p><p class=\"sum\">{}</p>",
        escaped(seller),
        escaped(&goods(lang, shown)),
        escaped(&amount),
    )
}

/// What is bought, in the payer's words. PayTR shows the same.
fn goods(lang: &str, shown: &PayPage) -> String {
    let code = match shown.document_kind.as_str() {
        "invoice" => "payment.pay.invoice",
        "quote" => "payment.pay.quote",
        _ => "payment.pay.other",
    };
    said(lang, code, &[("label", &shown.label)])
        .trim()
        .to_string()
}

/// The payer's form, with what was typed before. `wrong` is the field PayTR
/// would not take.
fn form(lang: &str, link: &str, typed: &HashMap<String, String>, wrong: Option<&str>) -> String {
    let fields: String = FIELDS
        .iter()
        .map(|(name, fill, kind, most)| {
            let value = typed.get(*name).map_or("", String::as_str);
            let marked = if wrong == Some(*name) {
                " aria-invalid=\"true\" aria-describedby=\"wrong\""
            } else {
                ""
            };
            format!(
                "<label for=\"{name}\">{}</label>\
                 <input id=\"{name}\" name=\"{name}\" type=\"{kind}\" autocomplete=\"{fill}\" \
                 maxlength=\"{most}\" value=\"{}\" required{marked}>",
                word(lang, &format!("payment.pay.field.{name}"), &[]),
                escaped(value),
            )
        })
        .collect();
    format!(
        "<form method=\"post\" action=\"/pay/{}\">{fields}<button type=\"submit\">{}</button></form>",
        escaped(link),
        word(lang, "payment.pay.go", &[]),
    )
}

/// Where the payment stands and what the payer can do about it.
fn standing(lang: &str, link: &str, seller: &str, shown: &PayPage) -> String {
    let code = match (shown.refund, shown.standing) {
        (Some(refund), _) => refund.message().to_string(),
        (None, Standing::Paid) if shown.test => "payment.pay.paid_test".to_string(),
        (None, other) => format!("payment.pay.{}", other.as_str()),
    };
    let next = match &shown.page {
        Some(page) => format!(
            "<p><a class=\"go\" rel=\"noreferrer\" href=\"{}\">{}</a></p>",
            escaped(page),
            word(lang, "payment.pay.back_to_paytr", &[]),
        ),
        None if shown.standing.may_start() => form(lang, link, &HashMap::new(), None),
        None => String::new(),
    };
    let head = if shown.standing == Standing::Waiting {
        format!("<meta http-equiv=\"refresh\" content=\"{ASK_AGAIN}\">")
    } else {
        String::new()
    };
    drawn(
        lang,
        &head,
        &format!(
            "{}<p role=\"status\">{}</p>{next}",
            about(lang, seller, shown),
            word(lang, &code, &[]),
        ),
    )
}

/// One line and nothing more: a link that names nothing here, or a fault.
fn line(lang: &str, code: &str) -> String {
    drawn(
        lang,
        "",
        &format!("<p role=\"status\">{}</p>", word(lang, code, &[])),
    )
}

fn trouble(lang: &str, err: &AppError) -> Response {
    if err.code == "payment.no_such_link" {
        return html(StatusCode::NOT_FOUND, line(lang, "payment.no_such_link"));
    }
    tracing::warn!(code = %err.code, "a pay page could not be shown");
    html(
        StatusCode::SERVICE_UNAVAILABLE,
        line(lang, "payment.pay.trouble"),
    )
}

/// Who is paid: the company that issued the document, and the workspace when it
/// has no name.
async fn seller(ctx: &Ctx, api: &Api, shown: &PayPage) -> Result<String, AppError> {
    if let Some(company) = &shown.seller {
        return Ok(company.clone());
    }
    Ok(xlarge_platform::tenant::get(&api.db, ctx.tenant().as_str())
        .await?
        .name)
}

/// `GET /pay/<link>`: where the payment stands. Nothing the payer's browser
/// brings back from PayTR is read.
async fn page(State(api): State<Api>, headers: HeaderMap, Path(link): Path<String>) -> Response {
    let lang = language_of(&headers);
    let ctx = match workspace(&api, &headers).await {
        Ok(Some(ctx)) => ctx,
        Ok(None) => return html(StatusCode::NOT_FOUND, line(&lang, "payment.no_such_link")),
        Err(err) => return trouble(&lang, &err),
    };
    match shown(&ctx, &api, &headers, &lang, &link).await {
        Ok(page) => html(StatusCode::OK, page),
        Err(err) => trouble(&lang, &err),
    }
}

async fn shown(
    ctx: &Ctx,
    api: &Api,
    headers: &HeaderMap,
    lang: &str,
    link: &str,
) -> Result<String, AppError> {
    let shown = engine::pay_page(ctx, link).await?;
    let seller = seller(ctx, api, &shown).await?;
    if shown.standing.may_start() && back_to(ctx, headers, link).is_none() {
        return Ok(no_way_back(lang, &seller, &shown));
    }
    Ok(standing(lang, link, &seller, &shown))
}

/// The address PayTR sends the payer back to: this workspace's own, as the
/// server was told it. The page is everybody's who has the link, and the host
/// a request names is whatever its sender wrote, so one of them could choose
/// where the next is sent after paying. It is taken only for this machine's.
fn back_to(ctx: &Ctx, headers: &HeaderMap, link: &str) -> Option<String> {
    let origin = xlarge_platform::mail::address_of(ctx.tenant()).or_else(|| {
        headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            .map(str::to_ascii_lowercase)
            .filter(|host| xlarge_platform::connector::is_this_machine(host))
            .map(|host| xlarge_platform::connector::origin_of(&host))
    })?;
    Some(format!("{}/pay/{link}", origin.trim_end_matches('/')))
}

/// The payer cannot be sent to PayTR, because nothing says where to come back
/// to. The seller's settings screen says what to set.
fn no_way_back(lang: &str, seller: &str, shown: &PayPage) -> String {
    tracing::warn!("a pay page cannot be opened: XLARGE_PUBLIC_URL is not set");
    drawn(
        lang,
        "",
        &format!(
            "{}<p role=\"alert\">{}</p>",
            about(lang, seller, shown),
            word(lang, "payment.pay.no_address", &[]),
        ),
    )
}

/// `POST /pay/<link>`: PayTR's page is asked for, and the payer goes on to it.
async fn start(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Path(link): Path<String>,
    Form(typed): Form<HashMap<String, String>>,
) -> Response {
    let lang = language_of(&headers);
    let ctx = match workspace(&api, &headers).await {
        Ok(Some(ctx)) => ctx,
        Ok(None) => return html(StatusCode::NOT_FOUND, line(&lang, "payment.no_such_link")),
        Err(err) => return trouble(&lang, &err),
    };
    let caller = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        crate::pay::peer_of(peer),
    )
    .await;
    // An IPv4 address a socket carried as IPv6 is said as the IPv4 it is.
    let ip = caller
        .parse::<IpAddr>()
        .map_or(caller, |ip| ip.to_canonical().to_string());
    match go(&ctx, &api, &headers, &lang, &link, &typed, ip).await {
        Ok(page) => html(StatusCode::OK, page),
        Err(err) => trouble(&lang, &err),
    }
}

async fn go(
    ctx: &Ctx,
    api: &Api,
    headers: &HeaderMap,
    lang: &str,
    link: &str,
    typed: &HashMap<String, String>,
    ip: String,
) -> Result<String, AppError> {
    let before = engine::pay_page(ctx, link).await?;
    let Some(back) = back_to(ctx, headers, link) else {
        return shown(ctx, api, headers, lang, link).await;
    };
    let field = |name: &str| typed.get(name).cloned().unwrap_or_default();
    let buyer = Buyer {
        name: field("name"),
        email: field("email"),
        address: field("address"),
        phone: field("phone"),
        ip,
    };
    let started = engine::pay_start(ctx, link, &buyer, &goods(lang, &before), &back, lang).await;
    let seller = seller(ctx, api, &before).await?;
    if let Err(err) = started {
        // What the payer can put right is said beside the form; the rest is
        // the seller's or PayTR's, and its code goes to the log.
        let wrong = err
            .field
            .as_deref()
            .filter(|_| err.code == "payment.paytr_buyer");
        if wrong.is_none() {
            tracing::warn!(code = %err.code, "PayTR's page could not be opened");
        }
        let code = match wrong {
            Some(_) => "payment.paytr_buyer",
            None => "payment.pay.not_opened",
        };
        return Ok(drawn(
            lang,
            "",
            &format!(
                "{}<p id=\"wrong\" class=\"wrong\" role=\"alert\">{}</p>{}",
                about(lang, &seller, &before),
                word(lang, code, &[]),
                form(lang, link, typed, wrong),
            ),
        ));
    }
    let now = engine::pay_page(ctx, link).await?;
    let Some(page) = &now.page else {
        return Ok(standing(lang, link, &seller, &now));
    };
    let page = escaped(page);
    Ok(drawn(
        lang,
        &format!("<meta http-equiv=\"refresh\" content=\"0;url={page}\">"),
        &format!(
            "{}<p role=\"status\">{}</p>\
             <p><a class=\"go\" rel=\"noreferrer\" href=\"{page}\">{}</a></p>",
            about(lang, &seller, &now),
            word(lang, "payment.pay.going", &[]),
            word(lang, "payment.pay.back_to_paytr", &[]),
        ),
    ))
}
