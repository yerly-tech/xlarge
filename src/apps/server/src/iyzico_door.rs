//! iyzico's public addresses on a workspace's own host.
//!
//! `POST /pay/iyzico/notice` is the one iyzico's server posts to after a
//! payment. No session: the host names the workspace, as it does for every
//! page here, and that is only where to look. The workspace's own secret then
//! decides: a notice signed with another's is refused, whatever address it was
//! sent to, in the words a workspace with no iyzico answers.
//!
//! A notice is not believed. It makes us ask iyzico for that page, and iyzico's
//! answer settles it (`engine::iyzico_told`). iyzico posts again every fifteen
//! minutes, three times, until it is answered 2xx
//! (https://docs.iyzico.com/en/advanced/webhook, read 2026-12-30), so that is
//! answered once what iyzico says is stored, or there is nothing to store.
//! Every other answer has no body: the caller is not told what was wrong.
//!
//! `/pay/iyzico/back/<page>` is where iyzico's page sends the payer's browser.
//! The token it brings is asked about in the same way, and the browser goes on
//! to the page it came from by a GET, which carries that page's own cookie: the
//! post that comes from iyzico's site does not.

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, FormRejection};
use axum::extract::{DefaultBodyLimit, Form, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;
use xlarge_module_payment::engine::{self, Heard};
use xlarge_module_payment::model::NoticeIn;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::AppError;

use crate::http::Api;
use crate::pay::{Callback, Webhook};
use crate::paytr_door::{counted, workspace};

/// Where iyzico's notice is posted: what the settings screen shows to copy.
const NOTICE_PATH: &str = xlarge_module_payment::settings::IYZICO_NOTICE_PATH;
const BACK_PATH: &str = "/pay/iyzico/back";

/// The most either may weigh. The notice's eight fields are a few hundred
/// bytes, and the browser brings one.
const MOST: usize = 8 * 1024;

pub fn router(api: Api) -> Router {
    Router::new()
        .route(NOTICE_PATH, post(notice))
        .route("/pay/iyzico/back/{*page}", post(back).get(onward))
        .layer(DefaultBodyLimit::max(MOST))
        .route_layer(axum::middleware::from_fn_with_state(
            api.door(),
            xlarge_door::workspaces::one_turn_each,
        ))
        // Outside the turn: a burst is refused before a workspace is opened.
        .route_layer(axum::middleware::from_fn_with_state(api.clone(), counted))
        .with_state(api)
}

/// Where iyzico sends the browser of whoever paid on `page` of this site.
pub(crate) fn back_to(headers: &HeaderMap, page: &str) -> String {
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("localhost");
    format!("https://{host}{BACK_PATH}{page}")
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
    let Ok(said) = serde_json::from_slice::<Webhook>(&body) else {
        return not_stored(&AppError::new("payment.bad_signature"));
    };
    let signature = headers
        .get("x-iyz-signature-v3")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let notice = NoticeIn {
        signature,
        event_type: said.event_type,
        payment_id: said.payment_id,
        token: said.token,
        conversation_id: said.conversation_id,
        status: said.status,
    };
    // The customer has paid, whatever this workspace may write now.
    let ctx = open_to_money(&ctx);
    match engine::iyzico_told(&ctx, notice).await {
        // Signed, and of no payment here: another shop on the same account.
        Ok(None) => StatusCode::OK.into_response(),
        Ok(Some(heard)) => match note(&ctx, &heard).await {
            Ok(()) => StatusCode::OK.into_response(),
            Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        },
        Err(err) => not_stored(&err),
    }
}

fn open_to_money(ctx: &Ctx) -> Ctx {
    ctx.still_writing_in("payment")
}

/// A notice that was not stored: the reason to the log by its code alone, and
/// none to the caller. iyzico not answering us, and a row that moved while it was
/// written, are faults of the moment, and ask for the notice again.
fn not_stored(err: &AppError) -> Response {
    if err.status >= 500 || matches!(err.status, 409 | 429) || err.code == "iyzico.unreachable" {
        tracing::error!(code = %err.code, "an iyzico notice could not be stored");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    tracing::warn!(code = %err.code, "an iyzico notice was refused");
    StatusCode::BAD_REQUEST.into_response()
}

/// The payer is back from iyzico's page. Whatever comes of asking, they are
/// shown the page they came from, which says how it stands from the books.
async fn back(
    State(api): State<Api>,
    headers: HeaderMap,
    uri: Uri,
    brought: Result<Form<Callback>, FormRejection>,
) -> Response {
    if let Ok(Form(brought)) = brought
        && !brought.token.is_empty()
        && let Err(err) = returned(&api, &headers, &brought.token).await
    {
        // The notice and the pass ask again.
        tracing::warn!(code = %err.code, "a payer came back and iyzico could not be asked");
    }
    onward(uri).await
}

async fn returned(api: &Api, headers: &HeaderMap, token: &str) -> Result<(), AppError> {
    let Some(ctx) = workspace(api, headers).await? else {
        return Ok(());
    };
    let ctx = open_to_money(&ctx);
    match engine::iyzico_back(&ctx, token).await? {
        Some(heard) => note(&ctx, &heard).await,
        None => Ok(()),
    }
}

/// On to the page the payer came from. Only the pages that open iyzico's are
/// gone on to, so the address leads nowhere else.
async fn onward(uri: Uri) -> Response {
    let page = uri.path().strip_prefix(BACK_PATH).unwrap_or_default();
    let ours = page == "/shop/cart"
        || ["/events/", "/learn/"].iter().any(|start| {
            page.strip_prefix(start).is_some_and(|rest| {
                rest.split('/')
                    .all(|piece| !piece.is_empty() && !piece.starts_with('.'))
            })
        });
    if ours {
        Redirect::to(page).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

/// What a door settled, in the workspace's own chain: the payment and the word.
/// Written by the machine, once. The money is already in the books, so a chain
/// that cannot be written is said loudly and iyzico is not answered: the line
/// is still owed, and the next notice of that page writes it.
async fn note(ctx: &Ctx, heard: &Heard) -> Result<(), AppError> {
    /// Two deliveries of one notice would both find its line missing.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Some(said) = &heard.unnoted else {
        return Ok(());
    };
    let _turn = ONE_AT_A_TIME.lock().await;
    let page = xlarge_platform::identity::digest_of(&heard.token);
    let written = async {
        if !in_the_chain(ctx, &page).await? {
            crate::note_in_the_chain_by_the_machine(
                ctx.handle(),
                ctx.tenant().as_str(),
                "payment.iyzico_settled",
                serde_json::json!({ "id": heard.attempt.id, "page": page, "said": said }),
            )
            .await?;
        }
        engine::iyzico_noted(ctx, &heard.attempt.id, &heard.token).await
    }
    .await;
    if let Err(err) = &written {
        tracing::error!(
            action = "payment.iyzico_settled",
            tenant = ctx.tenant().as_str(),
            error = %err,
            payment = %heard.attempt.id,
            "AUDIT NOT WRITTEN: a change was made and the chain does not say so"
        );
    }
    written
}

async fn in_the_chain(ctx: &Ctx, page: &str) -> Result<bool, AppError> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE seq FROM audit
             WHERE action = 'payment.iyzico_settled' AND input.page = $page LIMIT 1",
        )
        .bind(("page", page.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}
