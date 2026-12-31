//! This server's door: the crate `xlarge-door` serves the routes the web client
//! depends on for whatever product is installed (ADR 0031); this file is what
//! is xlarge's own about it — the demo's routes, which belong to no workspace
//! because they make one, and the tracing of every request.

use std::net::SocketAddr;
use std::path::Path;

use axum::Json;
use axum::Router;
use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use xlarge_platform::db::Db;
use xlarge_platform::registry::Registry;

pub use xlarge_door::http::{ApiError, bearer, with_client};

#[derive(Clone)]
pub struct Api {
    pub db: Db,
    /// Where this server keeps files: a folder, or a bucket. Decided once at
    /// boot; nothing here knows which it got.
    pub files: xlarge_platform::files::Store,
    pub registry: Registry,
    /// Which workspaces this server answers for: the one it was started with,
    /// or the one each request's host names (ADR 0026).
    pub served: crate::workspaces::Served,
    /// Each workspace's share of this server (`workspaces::IN_FLIGHT`).
    pub turns: crate::workspaces::Turns,
    /// Whether this server makes sandboxes at its bare domain (`demo.rs`).
    pub demo: Option<crate::demo::Demo>,
    /// Whether this server takes sign-ups at its bare domain (`sign_up.rs`).
    pub sign_up: Option<crate::sign_up::SignUp>,
    /// The header a proxy in front of this server writes the caller's address
    /// into, when there is one (`XLARGE_CLIENT_ADDRESS_HEADER`).
    pub client_header: Option<xlarge_door::http::ClientHeader>,
    /// Where the operator's privacy notice hangs (`XLARGE_LEGAL`). Kept when
    /// this server makes no sandboxes and takes no sign-ups, so a public form
    /// can still link it. None links nowhere.
    pub legal: Option<String>,
    /// The public site's base (`--site-domain`). A host under it is a site,
    /// answered as HTML, never by the signed-in app (spec 179). None means
    /// this server has no site base; a proved custom domain can still be one.
    pub site_domain: Option<String>,
}

/// As many rows as one exported file may carry in a test build: the door's
/// dial, turned down here so a test that reaches the ceiling can be run.
#[cfg(test)]
pub const MOST_ROWS: usize = 100;

impl Api {
    /// The same state as the door sees it: everything but the demo, which is
    /// this server's own.
    pub(crate) fn door(&self) -> xlarge_door::http::Api {
        xlarge_door::http::Api {
            db: self.db.clone(),
            files: self.files.clone(),
            registry: self.registry.clone(),
            served: self.served.clone(),
            turns: self.turns.clone(),
            client_header: self.client_header.clone(),
            limits: if cfg!(test) {
                xlarge_door::Limits::testing()
            } else {
                guard_limits()
            },
        }
    }
}

/// The door's guard as the operator set it at boot (`XLARGE_GUARD`, spec 169).
/// `on`, the default, holds the owner's numbers; `testing` leaves the counts
/// effectively off for the browser walks, which all come from one address, and
/// asks an open stream as often as the product does.
static GUARD: std::sync::OnceLock<xlarge_door::Limits> = std::sync::OnceLock::new();

/// Read `XLARGE_GUARD`, once, before anything serves. `testing` is a debug
/// build's alone: a release build refuses it rather than run without its guard.
pub fn set_guard(setting: &str) -> Result<(), xlarge_platform::error::AppError> {
    let limits = guard_limits_of(setting, !cfg!(debug_assertions))?;
    GUARD.set(limits).ok();
    Ok(())
}

/// The limits a setting names. `release` is the seam a test uses to prove the
/// refusal without building the release binary, as the clock and the company
/// model do.
fn guard_limits_of(
    setting: &str,
    release: bool,
) -> Result<xlarge_door::Limits, xlarge_platform::error::AppError> {
    match setting.trim() {
        "" | "on" => Ok(xlarge_door::Limits::default()),
        // A stream's pulse stays the product's. The Rust suite's is twenty
        // milliseconds, so that a test about a dismissal need not wait half a
        // minute. In the walks' server every open page then asked for its
        // session, and an open invoice for its conversation too, fifty times a
        // second, and a payment saved meanwhile waited past the walk's twenty
        // seconds (issue 349).
        "testing" if !release => Ok(xlarge_door::Limits {
            pulse: xlarge_door::Limits::default().pulse,
            ..xlarge_door::Limits::testing()
        }),
        "testing" => Err(xlarge_platform::error::AppError::new(
            "server.guard_testing_refused",
        )),
        other => Err(
            xlarge_platform::error::AppError::new("server.guard_on_or_off").with("given", other),
        ),
    }
}

/// The guard chosen at boot; the owner's numbers until `set_guard` is called.
fn guard_limits() -> xlarge_door::Limits {
    GUARD
        .get()
        .cloned()
        .unwrap_or_else(xlarge_door::Limits::default)
}

/// An extra hard cap on how many requests a minute one caller may make (spec
/// 023), set by the operator at boot (`XLARGE_RATE_PER_MINUTE`). Unset, there
/// is none: the door's guard (spec 169) is the limit.
static RATE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

pub fn set_rate(per_minute: u32) {
    RATE.set(per_minute).ok();
}

/// The operator's extra cap; none unless they set one, because the door's own
/// guard holds the owner's numbers (spec 169). A test build that said nothing
/// is not limited: one test makes hundreds of requests with one session, and
/// the test that is about this cap sets its own.
fn rate() -> u32 {
    RATE.get().copied().unwrap_or(u32::MAX)
}

/// The door, and the built client behind it when there is one (`--web`).
///
/// The client's fallback is attached before the site gate is layered on, never
/// after: `Router::fallback_service` puts its service in place without the
/// layers already on the router, so a fallback added afterwards answered a
/// site host with the app's page and the site was never seen (found
/// 2026-11-15, served mode). The gate is the last layer, so it runs first and
/// a site host is answered by its own router alone (spec 179).
pub fn router(api: Api, web: Option<&Path>) -> Router {
    let app = limited(api.clone(), rate());
    let app = match web {
        Some(folder) => with_client(app, folder),
        None => app,
    };
    let site = crate::site::router(api.clone());
    app.layer(axum::middleware::from_fn_with_state(
        crate::site::Gate { api, site },
        crate::site::only_the_site,
    ))
    // The site and the demo front door are answered outside `with_client`;
    // this outer layer puts the same headers on every answer (supply S-03).
    .layer(axum::middleware::from_fn(
        xlarge_door::http::security_headers,
    ))
}

pub(crate) fn limited(api: Api, per_minute: u32) -> Router {
    let rate = xlarge_door::rate::Rate::new(per_minute, api.client_header.clone());
    crate::modules::install();
    // The demo's front door belongs to no workspace: it makes one. A
    // sandbox's visitor keeps it for its hour (spec 011).
    let demo = Router::new()
        .route(
            "/start",
            get(crate::demo::visit).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .route(
            "/api/v1/demo",
            get(crate::demo::door).post(crate::demo::start),
        )
        .route("/api/v1/demo/code", post(crate::demo::ask_code))
        .route("/api/v1/demo/extend", post(crate::demo::extend))
        // A person of another role in the same sandbox, and ending it (spec
        // 132).
        .route("/api/v1/demo/switch", post(crate::demo::switch))
        .route("/api/v1/demo/end", post(crate::demo::end))
        // Signing up for the hosted service (spec 084), at the same bare
        // domain: the edge sends this path here when the front page is the
        // demo's.
        .route(
            "/api/v1/sign-up",
            get(crate::sign_up::about).post(crate::sign_up::make),
        )
        .route("/api/v1/sign-up/code", post(crate::sign_up::ask_code))
        .with_state(api.clone());
    // The edge's question before it takes a certificate (spec 084, spec 179):
    // a name under this server's domain is not counted as a caller. A proved
    // custom domain is answered here too, and those asks are capped inside
    // the handler, so a flood of other names cannot take certificates.
    let edge = Router::new()
        .route("/edge/ask", get(crate::sign_up::edge_ask))
        .with_state(api.clone());
    // The app catalog (spec 145) belongs to no workspace. The front page and
    // the pricing page read it before anybody signs in, and it names no
    // tenant, so it is not counted against a caller's minute. It is this
    // product's list: the shared door does not serve it, because a second
    // product does not sell these apps.
    xlarge_catalog::apps::catalog();
    let apps = Router::new()
        .route("/api/v1/apps", get(apps_catalog))
        .route("/api/v1/prices", get(public_prices))
        .with_state(api.clone());
    // Local-only: loopback, or `XLARGE_DEBUG_MEMORY=on` for the throwaway
    // compose whose host curl is not a loopback peer inside the container.
    let memory = Router::new()
        .route("/debug/memory", get(debug_memory))
        .with_state(api.clone());
    // A workspace's door for agents outside (spec 036): answered only where
    // the server offers it and the workspace's owner opened it.
    let connector = crate::connector::router(api.door());
    // The dealer door Yerly's server calls (spec 086): answered only where
    // the server opens it and the workspace has dealers.
    let dealers = crate::dealer_door::router(api.door());
    // The website's inquiry form (spec 091): answered only where the
    // workspace has leads and its owner switched the form on.
    let inquiries = crate::inquiry_form::router(api.clone());
    // WhatsApp's inbound door (spec 175). Merged after the shared door, so
    // it carries its own flood guard (spec 169) rather than missing the one
    // wrapped around the shared routes only.
    let door = api.door();
    let whatsapp = xlarge_door::guard::around(
        crate::whatsapp_door::router(door.clone()),
        xlarge_door::guard::Guard::new(door.client_header.clone(), &door.limits),
    );
    // A campaign mail's withdrawal link (spec 123): answered only where the
    // workspace has campaigns.
    let unsubscribe = crate::unsubscribe::router(api.door());
    // A short link (spec 178): the page it names, and one added to the count.
    // Nothing of who opened it is read.
    let short_links = crate::short_link::router(api.door());
    // A rating link (spec 178): one score, recorded once. Nothing of who
    // opened it is read.
    let ratings = crate::rating_page::router(api.door());
    // A signature or a certificate, checked with no session (spec 098, spec 099).
    let verify = crate::verify::router(api.door());
    // The instrument door (spec 096): answered only where the server opens
    // it and the workspace's owner opened it too.
    let instruments = crate::instrument_door::router(api.door());
    let pay = crate::pay::router(api.clone());
    // PayTR's notice and a workspace's pay page (spec 185).
    let paytr = crate::paytr_door::router(api.clone());
    // iyzico's notice, and where its page sends the payer back.
    let iyzico = crate::iyzico_door::router(api.clone());
    xlarge_door::http::router(api.door())
        .merge(demo)
        .merge(connector)
        .merge(dealers)
        .merge(inquiries)
        .merge(whatsapp)
        .merge(unsubscribe)
        .merge(short_links)
        .merge(ratings)
        .merge(verify)
        .merge(instruments)
        .merge(pay)
        .merge(paytr)
        .merge(iyzico)
        // Every caller counted, before a workspace is opened for them.
        .layer(axum::middleware::from_fn_with_state(
            rate,
            xlarge_door::rate::limit,
        ))
        // Uncounted: the edge's question, the catalog the front page reads
        // before a caller has a workspace, and the local idle-memory read
        // the many-tenants rehearsal samples (spec 151).
        .merge(edge)
        .merge(apps)
        .merge(memory)
        // Every request, named and timed, before anything else sees it.
        .layer(axum::middleware::from_fn(crate::trace::thread))
}

/// The app catalog, read with no session (spec 145). One list for every
/// caller: the core, the categories and the apps. Each app also names the
/// screens its modules put in the menu, so the site can open them without
/// inventing a picture.
async fn apps_catalog() -> Result<axum::Json<serde_json::Value>, ApiError> {
    Ok(axum::Json(catalog_json()?))
}

/// Allocator pages, pooled connections and door-count handles, for the
/// many-tenants rehearsal's after-idle sample (spec 151). Loopback, or
/// `XLARGE_DEBUG_MEMORY=on` on the throwaway compose.
async fn debug_memory(
    State(api): State<Api>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let local = peer
        .map(|axum::Extension(ConnectInfo(at))| at.ip().is_loopback())
        .unwrap_or(false);
    let asked = matches!(
        std::env::var("XLARGE_DEBUG_MEMORY").ok().as_deref(),
        Some("1" | "on")
    );
    if !local && !asked {
        return Err(StatusCode::NOT_FOUND);
    }
    let (size_in_use, size_allocated) = xlarge_platform::db::allocator_held();
    Ok(Json(serde_json::json!({
        "allocator": allocator_name(),
        "allocator_held": {
            "size_in_use": size_in_use,
            "size_allocated": size_allocated,
        },
        "pooled": api.db.pooled().await,
        "counted": xlarge_platform::door::counted(),
    })))
}

/// Which global allocator this binary carries. The `allocator_held` pair is
/// the macOS default zone's, so it describes the process only when that is the
/// allocator (spec 151, 2026-11-09).
fn allocator_name() -> &'static str {
    #[cfg(feature = "mimalloc")]
    {
        "mimalloc"
    }
    #[cfg(feature = "snmalloc")]
    {
        "snmalloc"
    }
    #[cfg(not(any(feature = "mimalloc", feature = "snmalloc")))]
    {
        "system"
    }
}

fn catalog_json() -> Result<serde_json::Value, ApiError> {
    static CACHED: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    if let Some(found) = CACHED.get() {
        return Ok(found.clone());
    }
    let built = catalog_with_screens()?;
    Ok(CACHED.get_or_init(|| built).clone())
}

fn catalog_with_screens() -> Result<serde_json::Value, ApiError> {
    let mut body = serde_json::to_value(xlarge_catalog::apps::catalog())
        .map_err(|_| xlarge_platform::error::AppError::internal("action.bad_output"))?;
    let manifests = crate::modules::manifests()?;
    let Some(apps) = body.get_mut("apps").and_then(|value| value.as_array_mut()) else {
        return Ok(body);
    };
    for app in apps {
        let modules = app
            .get("modules")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        let mut screens = Vec::new();
        for module in modules {
            let Some(key) = module.as_str() else {
                continue;
            };
            let Some(manifest) = manifests.iter().find(|one| one.key == key) else {
                continue;
            };
            for entry in &manifest.extends.nav {
                screens.push(serde_json::json!({
                    "label": entry.label,
                    "icon": entry.icon,
                }));
            }
        }
        if let Some(object) = app.as_object_mut() {
            object.insert("screens".into(), serde_json::Value::Array(screens));
        }
    }
    Ok(body)
}

/// The published price list, in the visitor's currency (spec 146). No
/// session: the site's pricing page reads it before anybody signs in. The
/// country picks the currency. Amounts stay minor units. A server with no
/// published list still names the currency and no lines.
async fn public_prices(
    axum::extract::State(api): axum::extract::State<Api>,
    axum::extract::Query(asked): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    let country = asked.get("country").map(String::as_str).unwrap_or("");
    let currency = xlarge_platform::prices::Currency::of_country(country);
    let platform = api.db.platform().await?;
    let list = xlarge_platform::prices::published(&platform).await?;
    let mut body = public_list(currency, list.as_ref());
    // The try form names the ticked apps. A price, a currency or a version
    // on the query is not read: the published list is the only price.
    if let Some(raw) = asked.get("apps") {
        body["picked"] = picked_month(currency, list.as_ref(), raw);
    }
    Ok(axum::Json(body))
}

/// How many named apps the public read will price. The try form ticks at
/// most ten. A longer query is cut, not refused: it is a read of the list,
/// and the rest is not a pick. There is no override; the catalog is smaller.
const PRICED_APPS: usize = 64;

fn picked_month(
    currency: xlarge_platform::prices::Currency,
    list: Option<&xlarge_platform::prices::PriceList>,
    raw: &str,
) -> serde_json::Value {
    let Some(list) = list else {
        return serde_json::json!({ "month": 0, "lines": [] });
    };
    let apps: Vec<String> = raw
        .split(',')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .take(PRICED_APPS)
        .collect();
    let shown = match xlarge_platform::prices::shown_month(list, currency, &apps) {
        Ok(shown) => shown,
        Err(err) => {
            tracing::debug!(code = %err.code, "the picked month could not be read");
            return serde_json::json!({ "month": 0, "lines": [] });
        }
    };
    let lines: Vec<serde_json::Value> = shown
        .lines
        .iter()
        .filter_map(|line| {
            let app = line.app.as_deref()?;
            let listed = list.lines.iter().any(|row| row.app.as_deref() == Some(app));
            if !listed {
                return None;
            }
            Some(serde_json::json!({
                "app": app,
                "amount": line.amount,
                "outsideCap": line.outside_cap,
            }))
        })
        .collect();
    serde_json::json!({ "month": shown.monthly, "lines": lines })
}

fn public_list(
    currency: xlarge_platform::prices::Currency,
    list: Option<&xlarge_platform::prices::PriceList>,
) -> serde_json::Value {
    let code = currency.code();
    let Some(list) = list else {
        return serde_json::json!({ "currency": code, "list": null });
    };
    let lines: Vec<serde_json::Value> = list
        .lines
        .iter()
        .map(|line| {
            let amount = line.amount(currency);
            serde_json::json!({
                "app": line.app,
                "bundle": line.bundle,
                "amount": amount,
                "quarter": xlarge_platform::prices::prepaid(
                    amount,
                    xlarge_platform::prices::QUARTER_TENTHS,
                ),
                "year": xlarge_platform::prices::prepaid(
                    amount,
                    xlarge_platform::prices::YEAR_TENTHS,
                ),
                "outsideCap": line.outside_cap,
            })
        })
        .collect();
    let cap = list.cap(currency);
    serde_json::json!({
        "currency": code,
        "list": {
            "version": list.version,
            "cap": cap,
            "quarter": xlarge_platform::prices::prepaid(
                cap,
                xlarge_platform::prices::QUARTER_TENTHS,
            ),
            "year": xlarge_platform::prices::prepaid(cap, xlarge_platform::prices::YEAR_TENTHS),
            "lines": lines,
        }
    })
}

#[cfg(test)]
mod tests {
    /// The guard is on unless asked otherwise, and `testing` is a development
    /// build's alone: a release build refuses it rather than serve unguarded
    /// (spec 169).
    #[test]
    fn the_guard_setting_is_on_and_testing_needs_a_development_build() {
        let on = super::guard_limits_of("", false).expect("the default");
        assert_eq!(on.ordinary_per_minute, 300);
        assert_eq!(on.costly_per_minute, 30);
        let named = super::guard_limits_of("on", true).expect("on in a release build");
        assert_eq!(named.ordinary_per_minute, 300);

        let testing = super::guard_limits_of("testing", false).expect("testing in a debug build");
        assert!(testing.ordinary_per_minute > 300);
        assert!(testing.costly_per_minute > 30);
        assert_eq!(
            testing.pulse, on.pulse,
            "a walk's open page is asked as often as anybody's"
        );

        let refused =
            super::guard_limits_of("testing", true).expect_err("testing in a release build");
        assert_eq!(refused.code, "server.guard_testing_refused");
        let other = super::guard_limits_of("off", false).expect_err("an unknown setting");
        assert_eq!(other.code, "server.guard_on_or_off");
    }
}
