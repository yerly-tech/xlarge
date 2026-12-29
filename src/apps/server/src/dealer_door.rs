//! The dealer door (spec 086): what Yerly's server calls for a dealer's Yerly
//! business, the XL side of the company's B2 connection.
//!
//! - `POST /dealer/v1/claim` turns an invitation's code into the link's key,
//!   answered once.
//! - `GET /dealer/v1/brand`, `GET /dealer/v1/catalog`: the brand page, and
//!   the catalog at this dealer's prices.
//! - `POST /dealer/v1/orders`, with an `Idempotency-Key`: an order, priced
//!   here, held against the credit limit and made a draft sales order.
//! - `GET /dealer/v1/orders`, `GET /dealer/v1/orders/{id}`: the link's own.
//!
//! Every route but the claim takes `Authorization: Bearer xld_…`, the key the
//! claim answered; a key is looked up in the workspace the host names (ADR
//! 0026), whichever road the request took, so another workspace's key opens
//! nothing here. Codes and parameters, never prose. Every write runs through
//! the registry as the machine acting for `dealer:<link>`, so it is in the
//! chain. XL calls nobody: Yerly's server comes here (ADRs 0016 and 0018).
//!
//! Off unless the server is started with `XLARGE_DEALER_DOOR=on`; off, every
//! route answers as an address nobody serves.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use xlarge_door::http::Api;
use xlarge_module_dealers::model::{Caller, Held};
use xlarge_module_dealers::{cards, links, orders};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

static OPEN: AtomicBool = AtomicBool::new(false);

/// Whether this server opens the dealer door: set once at start, from
/// `XLARGE_DEALER_DOOR`.
pub fn open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

pub fn set_open(open: bool) {
    OPEN.store(open, Ordering::Relaxed);
}

/// How many codes one caller may try at one workspace in an hour.
pub const CLAIMS_PER_HOUR: usize = 10;

/// How many requests one link may make in a minute.
pub const PER_LINK_PER_MINUTE: usize = 120;

/// The moments of the recent tries, by who and where.
static TRIES: LazyLock<Mutex<HashMap<String, Vec<DateTime<Utc>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Whether one more try fits `most` in `window`, counting it when it does.
fn fits(key: String, now: DateTime<Utc>, window: chrono::Duration, most: usize) -> bool {
    let mut tries = TRIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    note(&mut tries, key, now, window, most)
}

/// How long one key's tries still count. A claim is an hour; anything else,
/// a link's calls, is a minute. The sweep uses the key's own window, so a
/// link call does not forget a claim that is still inside its hour.
fn kept_for(key: &str) -> chrono::Duration {
    if key.starts_with("claim:") {
        chrono::Duration::hours(1)
    } else {
        chrono::Duration::minutes(1)
    }
}

/// Count `key` when it still fits. A key whose window has passed is dropped,
/// the way sign-up drops an address that has gone quiet.
fn note(
    tries: &mut HashMap<String, Vec<DateTime<Utc>>>,
    key: String,
    now: DateTime<Utc>,
    window: chrono::Duration,
    most: usize,
) -> bool {
    tries.retain(|stored, times| {
        let cutoff = now - kept_for(stored);
        times.retain(|at| *at > cutoff);
        !times.is_empty()
    });
    let seen = tries.entry(key).or_default();
    seen.retain(|at| *at > now - window);
    if seen.len() >= most {
        return false;
    }
    seen.push(now);
    true
}

pub fn router(api: Api) -> Router {
    Router::new()
        .route("/dealer/v1/claim", post(claim))
        .route("/dealer/v1/brand", get(brand))
        .route("/dealer/v1/catalog", get(catalog))
        .route("/dealer/v1/orders", get(list_orders).post(place))
        .route("/dealer/v1/orders/{id}", get(one_order))
        .route_layer(axum::middleware::from_fn_with_state(
            api.clone(),
            xlarge_door::workspaces::one_turn_each,
        ))
        .with_state(api)
}

/// Where a request is: its workspace and its database, where the door is open
/// and the workspace has dealers.
struct Here {
    tenant: TenantId,
    handle: Handle,
}

async fn here(api: &Api, headers: &HeaderMap) -> Result<Here> {
    let closed = || AppError::not_found("dealers.door_closed");
    if !open() {
        return Err(closed());
    }
    let tenant = api.served.workspace_of(headers).map_err(|_| closed())?;
    let live = xlarge_platform::entitlement::live(&api.db, tenant.as_str()).await?;
    if !live.contains("dealers") {
        return Err(closed());
    }
    let handle = xlarge_platform::context::for_a_visitor(&api.db, &tenant).await?;
    Ok(Here { tenant, handle })
}

/// The product's code, with its parameters, and a status.
fn refused(err: AppError) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_REQUEST);
    if status.is_server_error() {
        tracing::error!(code = %err.code, "the dealer door could not answer");
        return (status, Json(json!({ "code": err.code }))).into_response();
    }
    let mut said = json!({ "code": err.code });
    if let Some(field) = &err.field {
        said["field"] = json!(field);
    }
    if !err.params.is_empty() {
        said["params"] = json!(err.params);
    }
    (status, Json(said)).into_response()
}

/// The machine, in this workspace.
async fn machine(api: &Api, here: &Here) -> Result<Ctx> {
    Ctx::system(&api.db, &api.files, here.tenant.as_str()).await
}

/// The link a key names, counted against its minute, and the machine acting
/// for it.
async fn keyed(api: &Api, headers: &HeaderMap) -> Result<(Here, Caller, Ctx)> {
    let here = here(api, headers).await?;
    let unknown = || AppError::unauthorized("dealers.unknown_key");
    let key = xlarge_door::http::bearer(headers).ok_or_else(unknown)?;
    let caller = links::caller(&here.handle, key)
        .await?
        .ok_or_else(unknown)?;
    let now = api.db.clock().now();
    if !fits(
        format!("link:{}:{}", here.tenant.as_str(), caller.link),
        now,
        chrono::Duration::minutes(1),
        PER_LINK_PER_MINUTE,
    ) {
        return Err(AppError::too_many("dealers.too_many_calls"));
    }
    links::called(&here.handle, &caller.link, now).await?;
    let ctx = machine(api, &here)
        .await?
        .acting_for("dealer", &caller.link)?;
    Ok((here, caller, ctx))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Business {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Claiming {
    code: String,
    business: Business,
}

/// `POST /dealer/v1/claim`: `{code, business: {id, name}}`, answered
/// `{link, key}` once.
async fn claim(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<std::net::SocketAddr>>>,
    body: axum::body::Bytes,
) -> Response {
    let here = match here(&api, &headers).await {
        Ok(here) => here,
        Err(err) => return refused(err),
    };
    let Ok(asked) = serde_json::from_slice::<Claiming>(&body) else {
        return refused(AppError::new("dealers.bad_claim"));
    };
    let client = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|axum::Extension(ConnectInfo(at))| at),
    )
    .await;
    let now = api.db.clock().now();
    if !fits(
        format!("claim:{}:{client}", here.tenant.as_str()),
        now,
        chrono::Duration::hours(1),
        CLAIMS_PER_HOUR,
    ) {
        return refused(AppError::too_many("dealers.too_many_codes"));
    }
    let acted = async {
        let ctx = machine(&api, &here).await?;
        let registry = crate::modules::registry()?;
        registry
            .call(
                &ctx,
                "dealers.claim",
                json!({
                    "secret": asked.code,
                    "businessId": asked.business.id,
                    "businessName": asked.business.name,
                }),
            )
            .await
    };
    match acted.await {
        Ok(claimed) => {
            tracing::info!(tenant = here.tenant.as_str(), "a dealer's link was claimed");
            Json(json!({ "link": claimed["id"], "key": claimed["secret"] })).into_response()
        }
        Err(err) => refused(err),
    }
}

/// `GET /dealer/v1/brand`: the workspace's name, the text it wrote for its
/// dealers, its currency.
async fn brand(State(api): State<Api>, headers: HeaderMap) -> Response {
    let (_, _, ctx) = match keyed(&api, &headers).await {
        Ok(found) => found,
        Err(err) => return refused(err),
    };
    match cards::brand_page(&ctx).await {
        Ok(page) => Json(page).into_response(),
        Err(err) => refused(err),
    }
}

/// One product as a dealer sees it: at its own price.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Offered {
    sku: String,
    name: String,
    price: rust_decimal::Decimal,
    currency: String,
    vat: String,
    vat_rate: rust_decimal::Decimal,
}

#[derive(Debug, Deserialize)]
struct Paging {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

impl Paging {
    fn page(&self) -> Result<Page> {
        let mut asked = json!({});
        if let Some(cursor) = &self.cursor {
            asked["cursor"] = json!(cursor);
        }
        if let Some(limit) = self.limit {
            asked["limit"] = json!(limit);
        }
        xlarge_platform::wire::read(asked)
    }
}

/// `GET /dealer/v1/catalog?cursor=&limit=`: the products opened to the
/// dealers, at this dealer's tier's price, a page at a time.
async fn catalog(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(paging): Query<Paging>,
) -> Response {
    let (here, caller, ctx) = match keyed(&api, &headers).await {
        Ok(found) => found,
        Err(err) => return refused(err),
    };
    let read = async {
        let page = cards::open_catalog(&here.handle, paging.page()?).await?;
        let discount = cards::discount_of(&here.handle, &caller.tier).await?;
        let record = xlarge_platform::tenant::get_by_handle(&ctx).await?;
        let places =
            xlarge_module_currency::published::by_code(&here.handle, &record.base_currency)
                .await?
                .map_or(2, |currency| u32::try_from(currency.places).unwrap_or(2));
        let mut rows = Vec::new();
        for row in page.rows {
            let rate = xlarge_module_tax::published::by_code(&here.handle, &row.vat)
                .await?
                .map_or(rust_decimal::Decimal::ZERO, |rate| rate.rate);
            rows.push(Offered {
                sku: row.sku,
                name: row.name,
                price: cards::for_tier(row.price, discount, places),
                currency: record.base_currency.clone(),
                vat: row.vat,
                vat_rate: rate,
            });
        }
        Ok::<_, AppError>(json!({ "rows": rows, "next": page.next_cursor }))
    };
    match read.await {
        Ok(answer) => Json(answer).into_response(),
        Err(err) => refused(err),
    }
}

/// An order as the door answers it: what was ordered at what price, and the
/// sales order it became.
async fn shown(handle: &Handle, places: u32, mut held: Held) -> Result<Value> {
    // What the database keeps as 324 is 324.00 in lira.
    held.amount = cards::at_places(held.amount, places);
    for line in &mut held.lines {
        line.price = cards::at_places(line.price, places);
    }
    let sales = match &held.sales_order {
        Some(id) => xlarge_module_sales::published::order_to_deliver(handle, id)
            .await?
            .map(|order| json!({ "code": order.code, "state": order.state })),
        None => None,
    };
    Ok(json!({
        "id": held.id,
        "reference": held.reference,
        "note": held.note,
        "amount": held.amount,
        "currency": held.currency,
        "state": held.state,
        "lines": held.lines,
        "salesOrder": sales,
        "createdAt": held.created_at,
    }))
}

/// A write of a dealer's order, made or refused. One the business put behind an
/// approval has written nothing, and an order half of which waits is not one a
/// dealer may count on: it is refused here, and undone as any refusal is.
async fn made(
    registry: &xlarge_platform::registry::Registry,
    ctx: &Ctx,
    action: &str,
    input: Value,
) -> Result<Value> {
    let did = registry.dispatch(ctx, action, input).await?;
    match did.approval {
        None => Ok(did.answer),
        Some(_) => Err(AppError::conflict("approvals.write_waiting").with("action", action)),
    }
}

/// Make the sales order a held order becomes, as the dealer: the order, its
/// lines at the prices held, and the link between them; undone when any of it
/// is refused.
async fn make_the_sales_order(ctx: &Ctx, held: &Held, business: Option<String>) -> Result<()> {
    let registry = crate::modules::registry()?;
    let note = [
        business.map(|name| format!("Yerly: {name}")),
        held.reference.clone(),
        held.note.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let written = async {
        let order = made(
            &registry,
            ctx,
            "sales.create_order",
            json!({ "partner": held.dealer, "note": note }),
        )
        .await?;
        let id = order["id"]
            .as_str()
            .ok_or_else(|| AppError::internal("dealers.no_sales_order"))?
            .to_string();
        let lined = async {
            for line in &held.lines {
                made(
                    &registry,
                    ctx,
                    "sales.add_order_line",
                    json!({
                        "id": id, "product": line.sku, "qty": line.qty,
                        "unitPrice": line.price, "vatCode": line.vat,
                    }),
                )
                .await?;
            }
            made(
                &registry,
                ctx,
                "dealers.order_made",
                json!({ "id": held.id, "salesOrder": id }),
            )
            .await
        };
        if let Err(err) = lined.await {
            // The draft goes, so nothing half-made is left for the business.
            if let Ok(now) = registry.call(ctx, "sales.order", json!({ "id": id })).await
                && let Err(cancelled) = registry
                    .call(
                        ctx,
                        "sales.cancel_order",
                        json!({ "id": id, "version": now["version"] }),
                    )
                    .await
            {
                tracing::warn!(
                    kind = %cancelled.code,
                    "a draft order for a dealer was left"
                );
            }
            return Err(err);
        }
        Ok(())
    };
    if let Err(err) = written.await {
        if let Err(failed) = registry
            .call(ctx, "dealers.order_failed", json!({ "id": held.id }))
            .await
        {
            tracing::warn!(kind = %failed.code, "a dealer order was left held");
        }
        return Err(err);
    }
    Ok(())
}

/// `POST /dealer/v1/orders`: `{lines: [{sku, qty}], note?, reference?}`, with
/// an `Idempotency-Key`. The same key again answers the same order.
async fn place(State(api): State<Api>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (here, caller, ctx) = match keyed(&api, &headers).await {
        Ok(found) => found,
        Err(err) => return refused(err),
    };
    let Some(retry) = xlarge_door::http::retry_key(&headers)
        .map(str::trim)
        .filter(|key| !key.is_empty())
    else {
        return refused(AppError::new("dealers.retry_key_required"));
    };
    let Ok(input) = serde_json::from_slice::<Value>(&body) else {
        return refused(AppError::new("dealers.bad_order"));
    };
    // A price is the business's: an order that sends one is refused, not
    // quietly repriced (docs/invariants.md 369).
    let priced = input["lines"].as_array().is_some_and(|lines| {
        lines
            .iter()
            .any(|line| line.get("price").is_some() || line.get("unitPrice").is_some())
    });
    if priced {
        return refused(AppError::new("dealers.price_is_ours"));
    }
    // The dealer's order is kept first and the sales order made from it.
    if let Err(err) = ctx.refuse_read_only("sales", "dealers.place_order") {
        return refused(err);
    }
    let acted = async {
        let registry = crate::modules::registry()?;
        let key = Some(retry);
        let did =
            xlarge_platform::once::dispatch(&registry, &ctx, "dealers.place_order", input, key)
                .await?;
        if did.approval.is_some() && !did.answer["id"].is_string() {
            return Err(AppError::conflict("approvals.write_waiting"));
        }
        let id = did.answer["id"]
            .as_str()
            .ok_or_else(|| AppError::internal("dealers.not_held"))?
            .to_string();
        let held = orders::one(&here.handle, &caller.link, &id)
            .await?
            .ok_or_else(|| AppError::internal("dealers.not_held"))?;
        let held = if held.state == "held" && held.sales_order.is_none() {
            let business = cards::link_of(&here.handle, &caller.dealer)
                .await?
                .and_then(|link| link.business_name);
            make_the_sales_order(&ctx, &held, business).await?;
            orders::one(&here.handle, &caller.link, &id)
                .await?
                .ok_or_else(|| AppError::internal("dealers.not_held"))?
        } else {
            held
        };
        let (_, places) = orders::currency(&ctx).await?;
        shown(&here.handle, places, held).await
    };
    match acted.await {
        Ok(answer) => (StatusCode::CREATED, Json(answer)).into_response(),
        Err(err) => refused(err),
    }
}

/// `GET /dealer/v1/orders?cursor=&limit=`: this link's orders, newest first.
async fn list_orders(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(paging): Query<Paging>,
) -> Response {
    let (here, caller, ctx) = match keyed(&api, &headers).await {
        Ok(found) => found,
        Err(err) => return refused(err),
    };
    let read = async {
        orders::release(&ctx, &caller.dealer).await?;
        let page = orders::of_link(&here.handle, &caller.link, paging.page()?).await?;
        let (_, places) = orders::currency(&ctx).await?;
        let mut rows = Vec::new();
        for held in page.rows {
            rows.push(shown(&here.handle, places, held).await?);
        }
        Ok::<_, AppError>(json!({ "rows": rows, "next": page.next_cursor }))
    };
    match read.await {
        Ok(answer) => Json(answer).into_response(),
        Err(err) => refused(err),
    }
}

/// `GET /dealer/v1/orders/{id}`: one of this link's orders; another link's
/// is not found (docs/invariants.md 362).
async fn one_order(State(api): State<Api>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let (here, caller, ctx) = match keyed(&api, &headers).await {
        Ok(found) => found,
        Err(err) => return refused(err),
    };
    let read = async {
        orders::release(&ctx, &caller.dealer).await?;
        let held = orders::one(&here.handle, &caller.link, &id)
            .await?
            .ok_or_else(|| AppError::not_found("dealers.no_such_order"))?;
        let (_, places) = orders::currency(&ctx).await?;
        shown(&here.handle, places, held).await
    };
    match read.await {
        Ok(answer) => Json(answer).into_response(),
        Err(err) => refused(err),
    }
}

#[cfg(test)]
mod tests {
    use super::{CLAIMS_PER_HOUR, PER_LINK_PER_MINUTE, note};
    use chrono::{DateTime, Utc};
    use std::collections::HashMap;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().expect("an instant")
    }

    #[test]
    fn a_caller_past_the_window_is_dropped_when_someone_else_is_counted() {
        let mut tries = HashMap::new();
        let first = at("2026-06-01T12:00:00Z");
        assert!(note(
            &mut tries,
            "claim:acme:203.0.113.5".into(),
            first,
            chrono::Duration::hours(1),
            CLAIMS_PER_HOUR,
        ));
        let later = at("2026-06-01T13:00:01Z");
        assert!(note(
            &mut tries,
            "claim:acme:203.0.113.9".into(),
            later,
            chrono::Duration::hours(1),
            CLAIMS_PER_HOUR,
        ));
        assert!(
            !tries.contains_key("claim:acme:203.0.113.5"),
            "a caller past the hour stays in the map"
        );
        assert!(tries.contains_key("claim:acme:203.0.113.9"));
    }

    #[test]
    fn a_links_minute_does_not_forget_a_claim_still_inside_its_hour() {
        let mut tries = HashMap::new();
        let claim_at = at("2026-06-01T12:00:00Z");
        assert!(note(
            &mut tries,
            "claim:acme:203.0.113.5".into(),
            claim_at,
            chrono::Duration::hours(1),
            CLAIMS_PER_HOUR,
        ));
        let link_at = at("2026-06-01T12:02:00Z");
        assert!(note(
            &mut tries,
            "link:acme:link-1".into(),
            link_at,
            chrono::Duration::minutes(1),
            PER_LINK_PER_MINUTE,
        ));
        assert!(
            tries.contains_key("claim:acme:203.0.113.5"),
            "a claim inside its hour was dropped with the link's minute"
        );
        assert!(tries.contains_key("link:acme:link-1"));
    }
}
