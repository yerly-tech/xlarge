//! One door for every action, and the context a request opens.

use super::*;
use xlarge_platform::registry::{Became, Dispatched};

/// One door. A button, an agent and a script all arrive here.
///
/// A name can be an action or a screen, and the caller does not have to know
/// which: opening a screen is a read that answers with messages, saving a
/// record is a write that answers with a record. Both travel the same way, so
/// the client needs no router and no route table.
pub async fn action(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    body: std::result::Result<Json<Incoming>, axum::extract::rejection::JsonRejection>,
) -> Response {
    // A body that is not the shape the door expects is refused in the product's
    // own words, like everything else. Left to the framework it answered with an
    // English sentence, which a client in Turkish cannot translate.
    let request: ClientAction = match body {
        Ok(Json(request)) => request.into(),
        Err(rejection) => {
            tracing::debug!(reason = %rejection.body_text(), "a request body was not an action");
            let code = if rejection.status() == StatusCode::UNSUPPORTED_MEDIA_TYPE {
                "action.not_json"
            } else {
                "action.bad_input"
            };
            let mut err = AppError::new(code);
            err.status = rejection.status().as_u16();
            return ApiError(err).into_response();
        }
    };
    let client = caller_with_port(
        api.client_header.as_ref(),
        &headers,
        peer.map(|axum::Extension(ConnectInfo(at))| at),
    )
    .await;
    match dispatch_from(api, headers, request, &client).await {
        Ok(response) => response,
        Err(ApiError(err)) => ApiError(xlarge_platform::db::of_this_request(err)).into_response(),
    }
}

/// Who is knocking, as far as this server can tell: the address a proxy in
/// front of it wrote into the header it was configured with, or the
/// connection's own.
///
/// Behind a proxy every connection comes from the proxy, and one address for
/// everybody is a door one stranger can shut for all of them (`door.rs`). So a
/// server behind one is told which header carries the caller, and reads the
/// **last** value in it: a proxy appends what it saw to whatever the caller
/// sent, and everything before that is the caller's to invent.
pub fn client_of(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    header: Option<&HeaderName>,
) -> String {
    if let Some(name) = header
        && let Some(value) = headers
            .get_all(name)
            .iter()
            .next_back()
            .and_then(|value| value.to_str().ok())
        && let Some(last) = value.rsplit(',').map(str::trim).find(|v| !v.is_empty())
    {
        return last.to_string();
    }
    peer.map_or_else(|| "unknown".to_string(), |peer| peer.ip().to_string())
}

pub async fn dispatch(
    api: Api,
    headers: HeaderMap,
    request: ClientAction,
    client: &str,
) -> Result<Response, ApiError> {
    let client = Client {
        address: client.to_string(),
        port: None,
    };
    dispatch_from(api, headers, request, &client).await
}

/// `dispatch`, knowing the caller's port as well: what the product's traffic
/// record is told (`Product::traffic`).
pub async fn dispatch_from(
    api: Api,
    headers: HeaderMap,
    request: ClientAction,
    caller: &Client,
) -> Result<Response, ApiError> {
    let keyed = retry_key(&headers).is_some();
    let mut response = answered(api, headers, request, caller).await?;
    // Whoever sends a key asks to be told what became of it. A read, and a
    // sign-in the door answers itself, keep no key: answered, they are done.
    if keyed && !response.headers().contains_key(OUTCOME) {
        says(response.headers_mut(), Became::Done, false, None);
    }
    Ok(response)
}

async fn answered(
    api: Api,
    headers: HeaderMap,
    request: ClientAction,
    caller: &Client,
) -> Result<Response, ApiError> {
    let client = caller.address.as_str();
    // The second step's code, for a product that has one (spec 031): the
    // door's, once, for every product, before the product's own doors.
    if crate::second_step::is_its(&request.name) {
        let answer = crate::second_step::answer(&api, &headers, request.context, client).await?;
        return Ok(Json(answer).into_response());
    }

    // Signing in cannot require a session. Everything else does, and the list
    // of exceptions lives in one file rather than in each handler's habits.
    if product().is_door_action(&request.name) {
        // Signing in writes a session. Maintenance refuses it with the same
        // code as any other write; a screen is not this branch (ADR 0049).
        if let Some(err) = refuse_updating(&api.files) {
            return Err(err);
        }
        let tenant = api.served.workspace_of(&headers)?;
        let result = product()
            .door_action(
                &api.db,
                tenant.as_str(),
                &request.name,
                request.context,
                bearer(&headers),
                client,
            )
            .await?;
        let act = crate::Traffic {
            tenant,
            account: None,
            session: None,
            action: request.name.clone(),
            client: caller.clone(),
            at: api.db.clock().now(),
        };
        product().traffic(&api.db, act, Some(&result)).await;
        return Ok(answer_json(result));
    }

    // A request in words to the workspace's agent (spec 033): answered here,
    // where the registry is, because each of its steps is a call to it. It is
    // not an action, so no agent finds it among its tools.
    if request.name == xlarge_platform::agents::ASK {
        xlarge_platform::db::goes_on();
        let ctx = context_of(&api, &headers).await?;
        let answered =
            xlarge_platform::agents::ask_in_words(&api.registry, &ctx, request.context).await?;
        return Ok(Json(with_their_screens(&api.registry, answered)).into_response());
    }

    // A first version of one field (spec 095): answered here too, because the
    // person must be allowed the action the field's form submits.
    if request.name == xlarge_platform::agents::memory::DRAFT {
        xlarge_platform::db::goes_on();
        let ctx = context_of(&api, &headers).await?;
        let drafted =
            xlarge_platform::agents::draft_in_words(&api.registry, &ctx, request.context).await?;
        return Ok(Json(drafted).into_response());
    }

    // A screen is opened with whatever session the request had, or none: the
    // sign-in screen reads nothing and must be drawable by a stranger, while a
    // screen that reads rows refuses exactly as its action would.
    if let Some(screen) = xlarge_catalog::screen_of(&request.name) {
        if crate::second_step::screen_is_served(screen) {
            let messages = crate::second_step::draw(&api, &headers, screen).await?;
            return Ok(Json(messages).into_response());
        }
        // A stranger's screen is drawn by the door. Any other failure is the
        // request's own and is not turned into "no session": that answer ends
        // the browser's session, so a moment's database collision signed a
        // person out in the middle of signing in.
        let ctx = match context_of(&api, &headers).await {
            Ok(ctx) => Some(ctx),
            Err(err) if is_no_session(&err.0) => None,
            Err(err) => return Err(err),
        };
        let given = at_the_door(&api, &headers, screen, ctx.as_ref()).await?;
        let messages = drawn(&api, screen, ctx.as_ref(), &request.context, given).await?;
        return Ok(Json(messages).into_response());
    }

    // A read the product opens to anybody (spec 032), asked with no session.
    if bearer(&headers).is_none() && is_open_to_anybody(&api.registry, &request.name) {
        let tenant = api.served.workspace_of(&headers)?;
        let result = answer_a_stranger(
            &api.db,
            &api.files,
            &api.registry,
            tenant.as_str(),
            client,
            &request.name,
            request.context,
        )
        .await?;
        return Ok(answer_json(result));
    }

    // One sent without a name (spec 129) leaves no account in the trace, no
    // retry key and no traffic: nothing that says who sent it.
    let unnamed = xlarge_platform::registry::is_unnamed(&request.name);
    let ctx = context_recorded(&api, &headers, !unnamed).await?;
    count_a_guest(&ctx).await?;
    if request.name == "agents.review_status" {
        let did =
            xlarge_platform::once::review_status(&api.registry, &ctx, request.context).await?;
        return Ok(answer_of(did));
    }
    if request.name == "agents.review_again" {
        let card =
            xlarge_platform::agents::turn::review_again(&api.registry, &ctx, request.context)
                .await?;
        return Ok(answer_json(card));
    }
    // Legacy standalone cards sent ordinary retry keys. In a workspace
    // with several companies there is no safe way to infer their origin.
    if request.source_component_id.as_deref() == Some("steps")
        && !retry_key(&headers).is_some_and(|key| key.starts_with("review."))
        && xlarge_platform::identity::companies(ctx.handle())
            .await?
            .len()
            > 1
    {
        return Err(ApiError(AppError::conflict("agents.review_ended")));
    }
    // A list action writes its page into chunks instead of a value (spec 176).
    // Any other action leaves the sink unused and is answered from its value.
    let (result, chunks) = xlarge_platform::page::with_sink(async {
        // A write sent again with the same key lands once (spec 032).
        if unnamed {
            api.registry
                .dispatch(&ctx, &request.name, request.context)
                .await
        } else {
            xlarge_platform::once::dispatch(
                &api.registry,
                &ctx,
                &request.name,
                request.context,
                retry_key(&headers),
            )
            .await
        }
    })
    .await;
    let did = result?;
    if let Some(chunks) = chunks {
        return Ok(answer_chunks(chunks));
    }
    let is_a_write = api
        .registry
        .get(&request.name)
        .is_ok_and(|def| def.kind == xlarge_platform::registry::ActionKind::Write);
    // A write that went through is one act of the product's traffic record.
    if !unnamed && is_a_write {
        let act = crate::Traffic {
            tenant: ctx.tenant().clone(),
            account: Some(ctx.principal().user.clone()),
            session: ctx.principal().session.clone(),
            action: request.name.clone(),
            client: caller.clone(),
            at: ctx.now(),
        };
        product().traffic(&api.db, act, None).await;
    }
    Ok(if is_a_write {
        answer_of(did)
    } else {
        answer_json(did.answer)
    })
}

/// A write's answer, and beside it what became of the write.
pub(super) fn answer_of(did: Dispatched) -> Response {
    let mut response = answer_json(did.answer);
    let request = did.approval.as_deref();
    says(response.headers_mut(), did.became, did.repeat, request);
    response
}

/// What became of a write (`registry::Became`): `done`, `waiting`, `approved`,
/// `refused` or `unknown`, and `; repeat` after it on the answer of one that was sent
/// again with its key and ran nothing. On the answer of every write, and of
/// everything sent with a key. An error's answer has none: its status and code
/// say what it is. Beside the answer and not in it, because an action may call
/// its own fields by the same words. The clients read the same names
/// (`write-key.ts`).
pub const OUTCOME: HeaderName = HeaderName::from_static("x-xl-outcome");

/// Names the approval request behind a write that asked for one.
pub const APPROVAL: HeaderName = HeaderName::from_static("x-xl-approval");

fn says(headers: &mut HeaderMap, became: Became, repeat: bool, request: Option<&str>) {
    use axum::http::HeaderValue;
    let said = became.as_str();
    let said = if repeat {
        HeaderValue::from_str(&format!("{said}; repeat"))
    } else {
        Ok(HeaderValue::from_static(said))
    };
    match (said, request.map(HeaderValue::from_str).transpose()) {
        (Ok(said), Ok(request)) => {
            headers.insert(OUTCOME, said);
            if let Some(request) = request {
                headers.insert(APPROVAL, request);
            }
        }
        // Left without an outcome, which no client takes for done.
        _ => tracing::error!("what became of a write is not a header's text"),
    }
    // An app with an origin of its own (spec 073) reads a header only when the
    // answer says it may.
    headers.insert(
        axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("x-xl-approval, x-xl-outcome"),
    );
}

/// A list answer whose page was written straight into one buffer (spec 176).
/// The page is the chunk: no result set is built, and no copy of the page is.
fn answer_chunks(page: Vec<u8>) -> Response {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        )],
        axum::body::Body::from(axum::body::Bytes::from(page)),
    )
        .into_response()
}

/// A JSON answer handed over in bounded chunks (spec 176).
///
/// `Json(value)` turned the whole answer into one buffer before the first byte
/// was sent. A list answer is a page, and the burst of lists is what reaches a
/// workspace's cap first, so the answer is written through one fixed-size
/// buffer and each full buffer goes out as a chunk. What is held at once is a
/// chunk of the answer, not the result set; the bytes are still the JSON
/// `serde_json` would have written.
fn answer_json(value: serde_json::Value) -> Response {
    let (tx, rx) =
        tokio::sync::mpsc::channel::<std::result::Result<axum::body::Bytes, std::io::Error>>(2);
    tokio::task::spawn_blocking(move || {
        let mut writer = xlarge_platform::json_out::ChunkWriter::new(|chunk| {
            tx.blocking_send(Ok(axum::body::Bytes::copy_from_slice(chunk)))
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the caller left"))
        });
        if let Err(err) = serde_json::to_writer(&mut writer, &value) {
            tracing::debug!(error = %err, "a JSON answer could not be written");
            return;
        }
        if let Err(err) = writer.finish() {
            tracing::debug!(error = %err, "a JSON answer stopped before its last chunk");
        }
    });
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    (
        [(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        )],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

/// What a request in words came to, with each record a step made linked to
/// its own screen: `<module>.<kind>`, about its id, where the product has one
/// (spec 033). A kind with no screen of that name is not linked.
fn with_their_screens(
    registry: &xlarge_platform::registry::Registry,
    answered: xlarge_platform::agents::turn::Answered,
) -> serde_json::Value {
    let mut steps: Vec<serde_json::Value> = Vec::new();
    for step in &answered.steps {
        let mut shown = serde_json::to_value(step).unwrap_or(serde_json::Value::Null);
        if let Some(record) = &step.record {
            let module = xlarge_platform::entitlement::module_of(&step.action);
            let screen = format!("{module}.{}", record.kind);
            if product().surface(&screen).is_ok() {
                shown["opens"] = serde_json::json!({
                    "screen": format!("screen:{screen}"),
                    "about": { "id": record.id },
                });
            }
        }
        if matches!(
            step.outcome,
            xlarge_platform::agents::turn::Outcome::Waiting
        ) && let Some(subject) = registry.subject_of(&step.action)
        {
            let module = xlarge_platform::entitlement::module_of(&step.action);
            let screen = format!("{module}.{}", subject.kind);
            if product().surface(&screen).is_ok() {
                shown["opensAfter"] =
                    serde_json::json!({"screen":format!("screen:{screen}"),"field":subject.id});
            }
        }
        steps.push(shown);
    }
    let mut body = serde_json::json!({
        "words": answered.words,
        "steps": steps,
        "stopped": answered.stopped,
        "conversation": answered.conversation,
        "resume": answered.resume,
    });
    // What the model was sent, and what each reference means for the person
    // (spec 148). A choosing card has neither: no model was called.
    if let Some(sent) = &answered.sent {
        body["sent"] = serde_json::Value::String(sent.clone());
    }
    if let Some(record) = &answered.sent_record {
        body["sentRecord"] = serde_json::to_value(record).unwrap_or(serde_json::Value::Null);
    }
    if let Some(labels) = &answered.labels {
        body["labels"] = serde_json::to_value(labels).unwrap_or(serde_json::Value::Null);
    }
    body
}

/// The `Idempotency-Key` a write carries, if it carries one (spec 032).
pub fn retry_key(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
}

/// A guest's call, counted by their pass against the product's `guest_calls`
/// (spec 032); anybody else's is not counted here. A product that answers its
/// own action route calls this before the registry, as the door does.
pub async fn count_a_guest(ctx: &Ctx) -> xlarge_platform::error::Result<()> {
    let Some(pass) = ctx
        .principal()
        .session
        .as_deref()
        .filter(|_| ctx.principal().guest.is_some())
    else {
        return Ok(());
    };
    xlarge_platform::door::called(
        ctx.handle(),
        &format!("guest:{pass}"),
        product().guest_calls(),
        ctx.now(),
    )
    .await
}

/// Whether an action is a read the product opens to anybody (`<module>.public`,
/// spec 032).
pub fn is_open_to_anybody(registry: &Registry, name: &str) -> bool {
    registry
        .get(name)
        .is_ok_and(|def| xlarge_platform::permission::is_public(def.permission))
}

/// A read the product opens to anybody, asked with no session (spec 032):
/// answered as a stranger — never as the system — and counted by the caller's
/// address against the product's `stranger_calls`. A product that answers its
/// own action route calls this for the same answer.
pub async fn answer_a_stranger(
    db: &Db,
    files: &xlarge_platform::files::Store,
    registry: &Registry,
    tenant: &str,
    client: &str,
    name: &str,
    input: serde_json::Value,
) -> xlarge_platform::error::Result<serde_json::Value> {
    let ctx = Ctx::stranger(db, files, tenant).await?;
    let span = tracing::Span::current();
    span.record("tenant", ctx.tenant().as_str());
    span.record("actor", ctx.principal().user.as_str());
    xlarge_platform::door::called(
        ctx.handle(),
        &format!("public:{client}"),
        product().stranger_calls(),
        ctx.now(),
    )
    .await?;
    registry.call(&ctx, name, input).await
}

/// The token the request carried, if it carried one.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

/// Who is asking, for this tenant. One place, so there is no second way in.
pub async fn context_of(api: &Api, headers: &HeaderMap) -> Result<Ctx, ApiError> {
    context_recorded(api, headers, true).await
}

/// The language the device asked for, of the registry's (spec 210). The
/// client names the language it is reading in `x-xl-language`; a request
/// from outside a browser falls back to `Accept-Language`, then to English.
/// The platform's `negotiate` decides. A signed-in request reads the
/// person's and the workspace's choices first (`signed_in_language`); this
/// is what decides when neither is set, and for a stranger.
#[cfg(test)]
pub(super) fn language_of(headers: &HeaderMap) -> String {
    xlarge_platform::i18n::negotiate_request(headers)
        .tag
        .clone()
}

/// A signed-in request's language: the person's, the workspace's, the
/// device's, `en` (`xlarge_platform::language::negotiate_for`).
async fn signed_in_language(ctx: &Ctx, headers: &HeaderMap) -> Result<String, ApiError> {
    Ok(xlarge_platform::language::negotiate_for(ctx, headers)
        .await?
        .tag
        .clone())
}

/// `context_of`, saying in the request's trace whose it was only when asked:
/// an action sent without a name (spec 129) is not.
async fn context_recorded(
    api: &Api,
    headers: &HeaderMap,
    record_actor: bool,
) -> Result<Ctx, ApiError> {
    let token = bearer(headers).ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
    let tenant = api.served.workspace_of(headers)?;
    // The device in this product's words, worked out here and the browser's
    // own string dropped with the request (spec 037). A request that names no
    // browser is a program's. A product that lists no sessions keeps no
    // device at all (`Product::records_devices`).
    let device = product().records_devices().then(|| {
        xlarge_platform::identity::device_of(
            headers
                .get(axum::http::header::USER_AGENT)
                .and_then(|agent| agent.to_str().ok())
                .unwrap_or_default(),
        )
    });
    let ctx = Ctx::open_from(
        &api.db,
        &api.files,
        tenant.as_str(),
        token,
        device.as_deref(),
    )
    .await?;
    // A ticket is for listening and nothing else. Without this, a ticket found
    // in a browser's history would be a short-lived session. A connector's
    // access token is for the connector's own door (spec 036) and no other:
    // issued for one resource, it is accepted at that one.
    ctx.principal().refuse_unless_a_session()?;
    // A signed-in person is answered in their own language, then their
    // workspace's, then the device's (spec 210, Design 3).
    let language = signed_in_language(&ctx, headers).await?;
    let ctx = ctx.with_language(&language);
    // The token opened a session: the guard may count it on its own.
    crate::guard::signed_in();
    // Now that there is a session, every line this request writes says whose
    // workspace it was and who was asking.
    let span = tracing::Span::current();
    span.record("tenant", ctx.tenant().as_str());
    if record_actor {
        span.record("actor", ctx.principal().user.as_str());
    }
    Ok(ctx)
}
