use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::post;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::Registry;

use crate::http::Api;

use super::MOST_BYTES;
use super::codec::{Value, decode_call, from_json, xml_response};
use super::errors::{bad, call_error, unknown};
use super::plan::plan;

/// Run the planned calls. The first refusal stops the rest, in the registry's
/// own words. The `uid` has to be the key's person.
pub(super) async fn run(
    registry: &Registry,
    ctx: &Ctx,
    uid: &str,
    model: &str,
    method: &str,
    args: &[Value],
    kwargs: &Value,
) -> Result<Value> {
    if uid != ctx.principal().user {
        return Err(AppError::forbidden("xmlrpc.not_the_key_s_user"));
    }
    let planned = plan(registry, model, method, args, kwargs)?;
    let mut answers = Vec::with_capacity(planned.calls.len());
    let mut waits = false;
    for (name, input) in planned.calls {
        let did = registry.dispatch(ctx, &name, input).await?;
        waits |= did.approval.is_some();
        answers.push(did.answer);
    }
    // `true` says that all of them are done. Where one waits for an approval
    // the answers are given instead, and each says its own.
    if planned.many_are_true && answers.len() > 1 && !waits {
        return Ok(Value::Bool(true));
    }
    if answers.len() == 1 {
        return Ok(from_json(&answers[0]));
    }
    Ok(Value::Array(answers.iter().map(from_json).collect()))
}

fn version_value() -> Value {
    Value::Struct(vec![
        (
            "server_version".into(),
            Value::Str(env!("CARGO_PKG_VERSION").into()),
        ),
        ("server_serie".into(), Value::Str("0.1".into())),
        ("protocol_version".into(), Value::Int(1)),
    ])
}

fn same_database(api: &Api, headers: &HeaderMap, db: &str) -> Result<()> {
    if db.is_empty() {
        return Ok(());
    }
    let tenant = api.served.workspace_of(headers)?;
    if db == tenant.as_str() {
        Ok(())
    } else {
        Err(AppError::new("xmlrpc.wrong_database").with("database", db))
    }
}

fn string_param(params: &[Value], index: usize) -> Result<String> {
    match params.get(index) {
        Some(Value::Str(text)) => Ok(text.clone()),
        _ => Err(call_error()),
    }
}

/// `authenticate(db, login, password, env)`. A secret that is not an API key
/// is `false`, and the database is not asked who that password belongs to.
/// The login is the call's shape, not an address we look up: the key names
/// the account, and the answer is that account's id.
async fn authenticate(api: &Api, headers: &HeaderMap, params: &[Value]) -> Result<Value> {
    let db = string_param(params, 0)?;
    same_database(api, headers, &db)?;
    let _login = string_param(params, 1)?;
    let secret = match params.get(2) {
        Some(Value::Str(text)) => text.as_str(),
        _ => "",
    };
    if !secret.starts_with(xlarge_platform::apikeys::PREFIX) {
        return Ok(Value::Bool(false));
    }
    let tenant = api.served.workspace_of(headers)?;
    match Ctx::open(&api.db, &api.files, tenant.as_str(), secret).await {
        Ok(ctx) => Ok(Value::Str(ctx.principal().user.clone())),
        Err(err) if err.status == 401 => Ok(Value::Bool(false)),
        Err(err) => Err(err),
    }
}
async fn answer_common(api: &Api, headers: &HeaderMap, body: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(body).map_err(|_| bad())?;
    let call = decode_call(text)?;
    match call.name.as_str() {
        "version" => Ok(version_value()),
        "authenticate" => authenticate(api, headers, &call.params).await,
        other => Err(unknown(other)),
    }
}

fn uid_of(value: &Value) -> Result<String> {
    match value {
        Value::Str(text) if !text.is_empty() => Ok(text.clone()),
        Value::Int(number) => Ok(number.to_string()),
        _ => Err(call_error()),
    }
}

/// `execute_kw(db, uid, password, model, method, args, kwargs)`. A password
/// is a fault before any workspace is opened.
async fn execute(api: &Api, headers: &HeaderMap, params: &[Value]) -> Result<Value> {
    if params.len() < 5 {
        return Err(call_error());
    }
    let secret = match &params[2] {
        Value::Str(text) => text.as_str(),
        _ => "",
    };
    if !secret.starts_with(xlarge_platform::apikeys::PREFIX) {
        return Err(AppError::unauthorized("identity.no_session"));
    }
    let db = string_param(params, 0)?;
    same_database(api, headers, &db)?;
    let uid = uid_of(&params[1])?;
    let model = string_param(params, 3)?;
    let method = string_param(params, 4)?;
    let args = match params.get(5) {
        None => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(call_error()),
    };
    let kwargs = match params.get(6) {
        None | Some(Value::Nil) => Value::Struct(Vec::new()),
        Some(value @ Value::Struct(_)) => value.clone(),
        Some(_) => return Err(call_error()),
    };
    let tenant = api.served.workspace_of(headers)?;
    let ctx = Ctx::open(&api.db, &api.files, tenant.as_str(), secret).await?;
    run(&api.registry, &ctx, &uid, &model, &method, &args, &kwargs).await
}

async fn answer_object(api: &Api, headers: &HeaderMap, body: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(body).map_err(|_| bad())?;
    let call = decode_call(text)?;
    match call.name.as_str() {
        "execute_kw" => execute(api, headers, &call.params).await,
        other => Err(unknown(other)),
    }
}

async fn common(State(api): State<Api>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    xml_response(answer_common(&api, &headers, &body).await)
}

async fn object(State(api): State<Api>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    xml_response(answer_object(&api, &headers, &body).await)
}

fn limit() -> DefaultBodyLimit {
    DefaultBodyLimit::max(MOST_BYTES)
}

/// The two routes, still waiting for the door's state. `router` merges this
/// so the guard and the rate limit see `/xmlrpc/` the way they see `/api/`.
pub(crate) fn routes() -> Router<Api> {
    Router::new()
        .route("/xmlrpc/2/common", post(common).layer(limit()))
        .route("/xmlrpc/2/object", post(object).layer(limit()))
}

/// The routes with a state, and without the product the full door asks for.
/// A test posts a real body here.
#[cfg(test)]
pub(super) fn serve(api: Api) -> Router {
    routes().with_state(api)
}
