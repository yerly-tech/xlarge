//! Webhooks (spec 023): what happens in a workspace, told to an address its
//! owner gives.
//!
//! An endpoint is an `https` address the egress guard has checked, the events
//! it wants and a secret, shown to the owner once. Every such event in the
//! outbox becomes one delivery for it, once, and is posted as JSON with its
//! own id (`X-XL-Event-Id`), so a receiver drops a repeat, and a signature
//! against replay: `X-XL-Signature: t=<unix seconds>,v1=<HMAC-SHA256 of
//! "<t>.<body>">`, which a receiver refuses when it is more than five minutes
//! old (2026-10-03). A delivery that fails is tried
//! again after a minute, ten, an hour and six hours, and after the fifth
//! failure it is a dead letter the owner can send again by hand. An endpoint
//! with nothing but dead letters for a day is paused by itself, and the owner
//! is told.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::egress::Egress;
use crate::error::{AppError, Result};
use crate::page::Listing;
use crate::registry::{ActionDef, ActionKind};
use crate::wire::read;

/// How long after each failure the next try waits; a fifth failure is the
/// last.
pub const LADDER: [i64; 4] = [60, 600, 3_600, 21_600];
pub const ATTEMPTS: i64 = 5;

const ENDPOINT_FIELDS: &str = "record::id(id) AS id, url, array::join(events, ', ') AS events, \
     paused, paused_reason, \
     <string> created_at AS created_at, version";
const DELIVERY_FIELDS: &str = "record::id(id) AS id, record::id(endpoint) AS endpoint, event, \
     event_name, state, attempts, <string> next_at AS next_at, last_status, last_error, \
     IF delivered_at = NONE THEN NONE ELSE <string> delivered_at END AS delivered_at, \
     IF died_at = NONE THEN NONE ELSE <string> died_at END AS died_at, \
     <string> created_at AS created_at, state = 'dead' AS dead";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub id: String,
    pub url: String,
    /// Its events as a person writes them: `invoice.issued, sales.quote_accepted`.
    pub events: String,
    pub paused: bool,
    pub paused_reason: Option<String>,
    pub created_at: String,
    pub version: i64,
}

/// An endpoint as it is made: the one time its secret is shown.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    #[serde(flatten)]
    pub endpoint: Endpoint,
    pub secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub id: String,
    pub endpoint: String,
    pub event: String,
    pub event_name: String,
    /// `pending`, `delivered` or `dead`.
    pub state: String,
    pub attempts: i64,
    pub next_at: String,
    pub last_status: Option<i64>,
    pub last_error: Option<String>,
    pub delivered_at: Option<String>,
    pub died_at: Option<String>,
    pub created_at: String,
    /// A dead letter, which may be sent again.
    pub dead: bool,
}

/// An endpoint and its last deliveries.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointWithDeliveries {
    #[serde(flatten)]
    pub endpoint: Endpoint,
    pub deliveries: Vec<Delivery>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewEndpoint {
    pub url: String,
    /// The events, separated by commas or spaces: `invoice.issued,
    /// lab_results.out_of_spec`.
    pub events: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EndpointChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub events: Option<String>,
    #[serde(default)]
    pub paused: Option<bool>,
}

/// What one pass of the dispatcher did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dispatched {
    pub queued: usize,
    pub delivered: usize,
    pub failed: usize,
    pub dead: usize,
    pub paused: usize,
}

fn events_of(text: &str) -> Result<Vec<String>> {
    let mut events: Vec<String> = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    events.sort();
    events.dedup();
    let well_formed = |name: &str| {
        let mut parts = name.split('.');
        let (Some(module), Some(what), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        [module, what].iter().all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
    };
    if events.is_empty() || !events.iter().all(|name| well_formed(name)) {
        return Err(AppError::new("webhooks.events_named").on_field("events"));
    }
    Ok(events)
}

fn a_secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the operating system has a random source");
    format!("whsec_{}", hex::encode(bytes))
}

pub async fn endpoint(handle: &Handle, id: &str) -> Result<Endpoint> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ENDPOINT_FIELDS} FROM type::record('webhook_endpoint', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Endpoint> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("webhooks.no_such_endpoint").on_field("id"))
}

pub async fn endpoints(handle: &Handle) -> Result<Listing<Endpoint>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ENDPOINT_FIELDS} FROM webhook_endpoint ORDER BY created_at"
        ))
        .await
        .map_err(AppError::from)?;
    Ok(Listing {
        rows: response.take(0).map_err(AppError::from)?,
        next_cursor: None,
    })
}

/// An endpoint and its last two hundred deliveries, newest first.
pub async fn endpoint_with_deliveries(handle: &Handle, id: &str) -> Result<EndpointWithDeliveries> {
    let endpoint = endpoint(handle, id).await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {DELIVERY_FIELDS} FROM webhook_delivery
             WHERE endpoint = type::record('webhook_endpoint', $id)
             ORDER BY created_at DESC LIMIT 200"
        ))
        .bind(("id", endpoint.id.clone()))
        .await
        .map_err(AppError::from)?;
    Ok(EndpointWithDeliveries {
        deliveries: response.take(0).map_err(AppError::from)?,
        endpoint,
    })
}

/// A new endpoint at an address the egress guard accepts; its secret is shown
/// in this answer and never again.
pub async fn add(ctx: &Ctx, egress: &Egress, input: NewEndpoint) -> Result<Made> {
    let handle = ctx.handle();
    let (url, _, _) = egress.check(&input.url).await?;
    let events = events_of(&input.events)?;
    let secret = a_secret();
    let id = crate::ids::new_id();
    handle
        .guarded(
            "CREATE type::record('webhook_endpoint', $id) SET url = $url, events = $events,
                 secret = $secret, created_by = type::record('app_user', $by);",
        )
        .bind("id", id.clone())
        .bind("url", url)
        .bind("events", events)
        .bind("secret", secret.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    Ok(Made {
        endpoint: endpoint(handle, &id).await?,
        secret,
    })
}

/// Its events changed, or paused and resumed by hand.
pub async fn update(ctx: &Ctx, change: EndpointChange) -> Result<Endpoint> {
    let handle = ctx.handle();
    let found = endpoint(handle, &change.id).await?;
    if found.version != change.version {
        return Err(AppError::conflict("webhooks.stale").on_field("version"));
    }
    let events = match change.events.as_deref() {
        Some(text) => Some(events_of(text)?),
        None => None,
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('webhook_endpoint', $id) SET
                 events = $events ?? events,
                 paused = $paused ?? paused,
                 paused_reason = IF ($paused ?? NONE) = NONE THEN paused_reason ELSE NONE END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"webhooks.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("events", events)
        .bind("paused", change.paused)
        .run()
        .await?;
    endpoint(handle, &found.id).await
}

/// An endpoint removed, with its deliveries.
pub async fn remove(ctx: &Ctx, id: &str) -> Result<Endpoint> {
    let handle = ctx.handle();
    let found = endpoint(handle, id).await?;
    handle
        .guarded(
            "DELETE webhook_delivery WHERE endpoint = type::record('webhook_endpoint', $id);
             DELETE type::record('webhook_endpoint', $id);",
        )
        .bind("id", found.id.clone())
        .run()
        .await?;
    Ok(found)
}

/// A dead letter sent again: pending now, its count started over.
pub async fn resend(ctx: &Ctx, delivery: &str) -> Result<Delivery> {
    let handle = ctx.handle();
    let found = one_delivery(handle, delivery).await?;
    if found.state != "dead" {
        return Err(AppError::new("webhooks.not_dead").on_field("id"));
    }
    handle
        .guarded(
            "UPDATE type::record('webhook_delivery', $id) SET state = 'pending', attempts = 0,
                 next_at = <datetime> $now, died_at = NONE;",
        )
        .bind("id", found.id.clone())
        .bind("now", ctx.now())
        .run()
        .await?;
    one_delivery(handle, &found.id).await
}

pub async fn one_delivery(handle: &Handle, id: &str) -> Result<Delivery> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {DELIVERY_FIELDS} FROM type::record('webhook_delivery', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Delivery> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("webhooks.no_such_delivery").on_field("id"))
}

/// The signature header of a body at a moment: `t=<unix>,v1=<hex>`.
pub fn signature(secret: &str, at: i64, body: &[u8]) -> String {
    let mut signed = format!("{at}.").into_bytes();
    signed.extend_from_slice(body);
    format!(
        "t={at},v1={}",
        hex::encode(crate::egress::hmac_sha256(secret.as_bytes(), &signed))
    )
}

#[derive(Deserialize, SurrealValue)]
struct Due {
    id: String,
    endpoint: String,
    url: String,
    secret: String,
    event: String,
    event_name: String,
    payload: serde_json::Value,
    event_at: String,
    attempts: i64,
}

/// One pass: every wanted event queued once per endpoint, every delivery due
/// sent, failures moved up the ladder or set aside, and an endpoint with a
/// day of nothing but dead letters paused.
pub async fn dispatch(ctx: &Ctx, egress: &Egress) -> Result<Dispatched> {
    let handle = ctx.handle();
    let now = ctx.now();
    let mut done = Dispatched::default();

    // Erasure is internal. Check both the outbox and deliveries an older
    // server may already have queued before a takeout.
    // Queued: each endpoint's events since it was made, once.
    #[derive(Deserialize, SurrealValue)]
    struct Live {
        id: String,
        events: Vec<String>,
        created_at: DateTime<Utc>,
    }
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, events, created_at FROM webhook_endpoint WHERE paused = false")
        .await
        .map_err(AppError::from)?;
    let live: Vec<Live> = response.take(0).map_err(AppError::from)?;
    for endpoint in &live {
        let mut committed = handle
            .guarded(
                "LET $endpoint = type::record('webhook_endpoint', $id);
                 LET $sent = (SELECT VALUE event FROM webhook_delivery WHERE endpoint = $endpoint);
                 LET $new = (SELECT record::id(id) AS id, name, payload, at FROM _outbox
                             WHERE name != $internal AND name IN $events AND at >= <datetime> $since
                               AND record::id(id) NOTINSIDE $sent
                             ORDER BY at LIMIT 500);
                 FOR $event IN $new {
                     CREATE webhook_delivery SET endpoint = $endpoint, event = $event.id,
                         event_name = $event.name, payload = $event.payload,
                         event_at = $event.at, next_at = <datetime> $now;
                 };
                 RETURN array::len($new);",
            )
            .bind("id", endpoint.id.clone())
            .bind("internal", crate::erasure::DONE)
            .bind("events", endpoint.events.clone())
            .bind("since", endpoint.created_at)
            .bind("now", now)
            .run()
            .await?;
        done.queued += committed
            .answer::<Option<usize>>()
            .ok()
            .flatten()
            .unwrap_or(0);
    }

    // Sent: what is due on endpoints not paused, oldest first.
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(endpoint) AS endpoint, endpoint.url AS url,
                    endpoint.secret AS secret, event, event_name, payload,
                    <string> event_at AS event_at, attempts
             FROM webhook_delivery
             WHERE event_name != $internal AND state = 'pending'
               AND next_ns <= time::nano(<datetime> $now) AND endpoint.paused = false
             ORDER BY next_at LIMIT 100",
        )
        .bind(("internal", crate::erasure::DONE))
        .bind(("now", now))
        .await
        .map_err(AppError::from)?;
    let due: Vec<Due> = response.take(0).map_err(AppError::from)?;
    for delivery in due {
        // Claimed before the post, on the attempts just read. A second pass
        // that already listed this row updates nothing and does not post.
        // The dispatch job's lease moves with each post: a hundred of them,
        // ten seconds apiece, outlast the five minutes `jobs::claim` holds.
        crate::jobs::extend(handle, "webhooks.dispatch").await?;
        let attempts = delivery.attempts + 1;
        let hold = now + chrono::Duration::seconds(LADDER[0]);
        let won: Vec<i64> = handle
            .guarded(
                "UPDATE type::record('webhook_delivery', $id) SET attempts = $attempts,
                     next_at = <datetime> $hold
                 WHERE state = 'pending' AND attempts = $seen
                 RETURN VALUE attempts",
            )
            .bind("id", delivery.id.clone())
            .bind("attempts", attempts)
            .bind("seen", delivery.attempts)
            .bind("hold", hold)
            .run()
            .await?
            .answer()?;
        if won.is_empty() {
            continue;
        }
        let body = serde_json::to_vec(&serde_json::json!({
            "id": delivery.event,
            "event": delivery.event_name,
            "at": delivery.event_at,
            "data": delivery.payload,
        }))
        .map_err(|_| AppError::internal("webhooks.body"))?;
        let headers = vec![
            ("content-type".to_string(), "application/json".to_string()),
            ("x-xl-event-id".to_string(), delivery.event.clone()),
            ("x-xl-event".to_string(), delivery.event_name.clone()),
            (
                "x-xl-signature".to_string(),
                signature(&delivery.secret, now.timestamp(), &body),
            ),
        ];
        let outcome = egress.call("POST", &delivery.url, headers, body).await;
        let (status, error) = match &outcome {
            Ok(answer) if (200..300).contains(&answer.status) => (Some(answer.status), None),
            Ok(answer) => (
                Some(answer.status),
                Some(format!("status {}", answer.status)),
            ),
            Err(err) => (None, Some(err.code.clone())),
        };
        let (state, next_at) = match &error {
            None => ("delivered", now),
            Some(_) if attempts >= ATTEMPTS => ("dead", now),
            Some(_) => {
                let wait = LADDER[usize::try_from(attempts - 1)
                    .unwrap_or(0)
                    .min(LADDER.len() - 1)];
                ("pending", now + chrono::Duration::seconds(wait))
            }
        };
        match state {
            "delivered" => done.delivered += 1,
            "dead" => done.dead += 1,
            _ => done.failed += 1,
        }
        handle
            .guarded(
                "UPDATE type::record('webhook_delivery', $id) SET state = $state,
                     attempts = $attempts, next_at = <datetime> $next_at, last_status = $status ?? NONE,
                     last_error = $error ?? NONE,
                     delivered_at = IF $state = 'delivered' THEN <datetime> $now ELSE delivered_at END,
                     died_at = IF $state = 'dead' THEN <datetime> $now ELSE died_at END
                 WHERE state = 'pending' AND attempts = $attempts;",
            )
            .bind("id", delivery.id.clone())
            .bind("state", state.to_string())
            .bind("attempts", attempts)
            .bind("next_at", next_at)
            .bind("status", status.map(i64::from))
            .bind("error", error)
            .bind("now", now)
            .run()
            .await?;
    }

    // Paused: a day of nothing but dead letters since the last delivery.
    #[derive(Deserialize, SurrealValue)]
    struct Quiet {
        id: String,
        url: String,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, url FROM webhook_endpoint
             WHERE paused = false
               AND { LET $endpoint = $this.id;
                   (SELECT VALUE id FROM webhook_delivery
                    WHERE endpoint = $endpoint AND state = 'dead' AND died_at <= <datetime> $day_ago)[0] != NONE }
               AND { LET $endpoint = $this.id;
                   (SELECT VALUE id FROM webhook_delivery
                    WHERE endpoint = $endpoint AND state = 'delivered'
                      AND delivered_at > <datetime> $day_ago)[0] = NONE }",
        )
        .bind(("day_ago", now - chrono::Duration::hours(24)))
        .await
        .map_err(AppError::from)?;
    let quiet: Vec<Quiet> = response.take(0).map_err(AppError::from)?;
    for endpoint in quiet {
        handle
            .guarded(
                "UPDATE type::record('webhook_endpoint', $id) SET paused = true,
                     paused_reason = 'dead_letters', version = version + 1;",
            )
            .bind("id", endpoint.id.clone())
            .run()
            .await?;
        crate::notify::raise(
            handle,
            crate::notify::Message {
                rule: Some("webhooks.paused".into()),
                about: Some(format!("{}:{}", endpoint.id, now.timestamp())),
                ..crate::notify::Message::to(
                    crate::notify::To::Role(crate::identity::Role::Owner),
                    "webhooks.alert.paused",
                )
                .at(crate::notify::Level::Danger)
                .with(serde_json::json!({ "url": endpoint.url }))
                .pointing_at("screen:webhooks.endpoints")
            },
        )
        .await?;
        done.paused += 1;
    }
    Ok(done)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ById {
    id: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The owner's: who is told what, at which address.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "webhooks.endpoints",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Every webhook endpoint, its events and whether it is paused",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&endpoints(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "webhooks.endpoint",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One webhook endpoint and its last deliveries",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&endpoint_with_deliveries(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "webhooks.add",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A webhook endpoint at a public https address; its secret is shown once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = add(&ctx, &crate::egress::current(), read(input)?).await?;
                    out(&made)
                })
            },
        },
        ActionDef {
            name: "webhooks.update",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A webhook endpoint's events changed, or it paused or resumed",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { out(&update(&ctx, read(input)?).await?) }),
        },
        ActionDef {
            name: "webhooks.remove",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A webhook endpoint removed, with its deliveries",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&remove(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "webhooks.delivery",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One webhook delivery, its tries and its last answer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&one_delivery(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "webhooks.resend",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A dead letter sent again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&resend(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "webhooks.dispatch",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Queue the events endpoints want, send what is due, set aside what keeps failing",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&dispatch(&ctx, &crate::egress::current()).await?) })
            },
        },
    ]
}
