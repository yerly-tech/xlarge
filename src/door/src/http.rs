//! The HTTP surface: the routes the web client depends on, and a health check.
//!
//! There is no controller per module and no route file to keep in step with
//! anything. A request names an action; the registry knows the rest. A screen
//! is fetched by name; the module's definition and one action produce it. This
//! is why adding a module adds no routes.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use xlarge_catalog::{ClientAction, Envelope, Incoming, ServerMessage, SurfaceDef};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::error::AppError;
use xlarge_platform::follow::Followable;
use xlarge_platform::registry::Registry;

use crate::{Limits, product};

#[derive(Clone)]
pub struct Api {
    pub db: Db,
    /// Where this server keeps files: a folder, or a bucket. Decided once at
    /// boot; nothing here knows which it got.
    pub files: xlarge_platform::files::Store,
    pub registry: Registry,
    /// Which workspaces this server answers for: the one it was started with,
    /// or the one each request's host names (ADR 0026). A session lives in its
    /// workspace's own database, so a token cannot say which workspace it
    /// belongs to; the request does, and every handler asks it here.
    pub served: crate::workspaces::Served,
    /// Each workspace's share of this server (`workspaces::IN_FLIGHT`).
    pub turns: crate::workspaces::Turns,
    /// The dials a test build turns down.
    pub limits: Limits,
    /// The header a proxy in front of this server writes the caller's address
    /// into, and the proxy that may write it (`XLARGE_CLIENT_ADDRESS_HEADER`,
    /// `XLARGE_TRUSTED_PROXY`). `None` means callers reach this server directly
    /// and the connection says who they are.
    pub client_header: Option<ClientHeader>,
}

/// The header that names the caller, and the one proxy whose word it is
/// (spec 014, the company's C3).
///
/// Behind a proxy the header is the only way to tell callers apart, and anybody
/// who reaches the server past the proxy — another container on the same
/// network, a tunnel to the server's loopback — can write any address they like
/// into it. So the header is read only on a connection that comes from the
/// proxy itself, and every other connection is the address it comes from.
#[derive(Clone, Debug)]
pub struct ClientHeader {
    pub name: HeaderName,
    pub proxy: TrustedProxy,
    /// The header the same proxy writes the caller's source port into
    /// (`XLARGE_CLIENT_PORT_HEADER`), read under the same rule as the address:
    /// only on a connection from the proxy (Yerly's spec 029).
    pub port: Option<HeaderName>,
}

/// Who is knocking: an address, and the source port it came from when the
/// server can tell. Behind a proxy, a port is only what the proxy saw; the
/// connection's own port is the proxy's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub address: String,
    pub port: Option<u16>,
}

/// The proxy, by address or by the name its network gives it. A name is looked
/// up again at most every half minute, because a container that restarts may
/// come back at another address.
#[derive(Clone, Debug)]
pub struct TrustedProxy {
    host: String,
    known: std::sync::Arc<std::sync::Mutex<Option<Looked>>>,
}

/// A name's addresses, and when they were looked up.
type Looked = (std::time::Instant, Vec<std::net::IpAddr>);

impl TrustedProxy {
    /// How long a name's addresses are believed before it is looked up again.
    const FRESH: std::time::Duration = std::time::Duration::from_secs(30);

    pub fn named(host: &str) -> Self {
        TrustedProxy {
            host: host.trim().to_string(),
            known: std::sync::Arc::default(),
        }
    }

    /// Whether a connection from this address is the proxy's.
    pub async fn is(&self, peer: std::net::IpAddr) -> bool {
        let peer = peer.to_canonical();
        if let Ok(address) = self.host.parse::<std::net::IpAddr>() {
            return address.to_canonical() == peer;
        }
        let fresh = self
            .known
            .lock()
            .ok()
            .and_then(|known| known.clone())
            .filter(|(at, _)| at.elapsed() < Self::FRESH)
            .map(|(_, addresses)| addresses);
        let addresses = match fresh {
            Some(addresses) => addresses,
            None => {
                let found: Vec<std::net::IpAddr> = tokio::net::lookup_host((self.host.as_str(), 0))
                    .await
                    .map(|found| found.map(|at| at.ip().to_canonical()).collect())
                    .unwrap_or_else(|err| {
                        tracing::warn!(host = self.host, error = %err, "the trusted proxy's name did not resolve");
                        Vec::new()
                    });
                if let Ok(mut known) = self.known.lock() {
                    *known = Some((std::time::Instant::now(), found.clone()));
                }
                found
            }
        };
        addresses.contains(&peer)
    }
}

/// Who is knocking: the proxy's header when the connection is the proxy's, and
/// the connection's own address otherwise (`client_of`).
pub async fn caller(
    header: Option<&ClientHeader>,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> String {
    caller_with_port(header, headers, peer).await.address
}

/// `caller`, with the source port: the proxy's port header when the
/// connection is the proxy's and it names one, the connection's own port when
/// there is no proxy, and none when a proxy said nothing of it.
pub async fn caller_with_port(
    header: Option<&ClientHeader>,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Client {
    let mut trusted = None;
    if let (Some(header), Some(at)) = (header, peer)
        && header.proxy.is(at.ip()).await
    {
        trusted = Some(header);
    }
    Client {
        address: client_of(headers, peer, trusted.map(|header| &header.name)),
        port: port_of(headers, peer, trusted.map(|header| header.port.as_ref())),
    }
}

/// The caller's source port. `trusted` is the proxy's port header when the
/// connection is the proxy's (`Some(None)`: the proxy names no port header),
/// and `None` when the connection is not a proxy's: then the connection's own
/// port is the caller's, and a header saying otherwise is the caller's to
/// invent. The last value, as for the address.
pub fn port_of(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    trusted: Option<Option<&HeaderName>>,
) -> Option<u16> {
    match trusted {
        Some(Some(name)) => headers
            .get_all(name)
            .iter()
            .next_back()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.rsplit(',').map(str::trim).find(|v| !v.is_empty()))
            .and_then(|last| last.parse::<u16>().ok()),
        Some(None) => None,
        None => peer.map(|peer| peer.port()),
    }
}

/// The router, and the built web client behind it.
///
/// The client is served at every address the API does not answer, and an
/// address that is not a file is answered with the client's page, so a link to
/// a screen opens the client rather than a blank 404. The first run in the
/// deployment guide opens this server's own address, and before this nothing
/// was served there at all.
pub fn with_client(router: Router, folder: &std::path::Path) -> Router {
    use tower_http::services::{ServeDir, ServeFile};
    let client = ServeDir::new(folder).not_found_service(ServeFile::new(folder.join("index.html")));
    // The headers go on after the fallback is in place, so a page served by
    // the client carries them too (security review 2026-11-27, finding 4).
    router
        .fallback_service(client)
        .layer(axum::middleware::from_fn(security_headers))
}

/// What every page's policy says, whoever draws it:
/// everything from this origin by default; no plugin, no `<base>` that moves
/// relative addresses elsewhere, and a form posts only here. Style may be
/// inline: the client's templates carry `style` attributes and the pages the
/// server draws itself (unsubscribe, verify, rating, the site) carry a
/// `<style>` block. A style cannot run code or send anything; a script can,
/// and no policy below lets an inline one run.
macro_rules! every_page {
    () => {
        "default-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; \
         font-src 'self'; style-src 'self' 'unsafe-inline'; "
    };
}

/// The mail add-in is drawn by Outlook in a frame, and only by these hosts
/// (`docs/addin`). Every other page may be framed by nobody.
macro_rules! mail_frame_ancestors {
    () => {
        "frame-ancestors https://outlook.office.com https://outlook.office365.com \
         https://outlook.live.com https://outlook-sdf.office.com"
    };
}

/// The web client's policy, built once. Scripts come
/// only from this origin; `'wasm-unsafe-eval'` lets the camera's compiled
/// barcode reader (`camera.ts`, served from here) be compiled, and evaluates
/// no text as code. A call reaches this origin, which in CSP 3 covers its own
/// `ws:`/`wss:` too, and the qualified-signature program on the person's own
/// computer (`src/apps/sign/src/helper.rs`, port 9376), nothing else. Pictures
/// are this origin's, `data:` (a chart's SVG) or `blob:` (a file fetched with
/// the bearer and shown from memory); a frame is this origin's or a `blob:`
/// (an export's preview).
pub const APP_POLICY: &str = concat!(
    every_page!(),
    "script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' http://127.0.0.1:9376; \
     img-src 'self' data: blob:; frame-src 'self' blob:; frame-ancestors 'none'"
);

/// The mail add-in's pane under `/addin/`: framed by the Outlook hosts, and
/// Office's add-in runtime, which a pane must load from Microsoft's own
/// address (`https://appsforoffice.microsoft.com/lib/1/hosted/office.js`).
/// That origin is named here and nowhere else.
pub const ADDIN_POLICY: &str = concat!(
    every_page!(),
    "script-src 'self' https://appsforoffice.microsoft.com; connect-src 'self'; \
     img-src 'self' data: blob:; ",
    mail_frame_ancestors!()
);

/// A business's published site (spec 179), which the site gate marks with
/// [`PublishedSite`]. Its scripts and calls are as strict as the app's; its
/// pictures may be any web address the writer gave (`image_src` in the
/// website module), and an event's live stream is a frame of the address the
/// organiser named.
pub const SITE_POLICY: &str = concat!(
    every_page!(),
    "script-src 'self'; connect-src 'self'; img-src 'self' data: blob: https: http:; \
     frame-src 'self' https:; frame-ancestors 'none'"
);

/// Put on a response by the site gate: the page is a published site's, and
/// carries [`SITE_POLICY`] instead of the app's.
#[derive(Clone, Copy, Debug)]
pub struct PublishedSite;

/// The headers every answer carries, and the content policy of an HTML page
/// (security review 2026-11-27, finding 4).
///
/// An HTML answer carries [`APP_POLICY`], [`ADDIN_POLICY`] under `/addin/`,
/// or [`SITE_POLICY`] when the site gate marked it; an answer that is not
/// HTML (the API's JSON, a script, a font) carries none.
///
/// A page that a browser draws may not be put in another site frame. The one
/// exception is the add-in path, whose page is a task pane inside Outlook: it
/// names the mail hosts that draw it and carries no `X-Frame-Options`, because
/// that header cannot name an allowed origin. Strict-Transport-Security is
/// sent only when the request was secure (its own scheme, or the proxy in
/// front said so), so a plain-HTTP install does not send a promise it cannot
/// keep; a browser ignores the header over plain HTTP anyway.
pub async fn security_headers(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let addin = {
        let path = request.uri().path();
        path == "/addin" || path.starts_with("/addin/")
    };
    let secure = request.uri().scheme_str() == Some("https")
        || request
            .headers()
            .get("x-forwarded-proto")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(',')
                    .next()
                    .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
            });
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        "referrer-policy",
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        "x-content-type-options",
        axum::http::HeaderValue::from_static("nosniff"),
    );
    if secure {
        headers.insert(
            "strict-transport-security",
            axum::http::HeaderValue::from_static("max-age=31536000"),
        );
    }
    let html = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    let site = response.extensions().get::<PublishedSite>().is_some();
    let headers = response.headers_mut();
    if html {
        headers.insert(
            "content-security-policy",
            axum::http::HeaderValue::from_static(if addin {
                ADDIN_POLICY
            } else if site {
                SITE_POLICY
            } else {
                APP_POLICY
            }),
        );
        if !addin {
            headers.insert(
                "x-frame-options",
                axum::http::HeaderValue::from_static("DENY"),
            );
        }
    }
    response
}

pub fn router(mut api: Api) -> Router {
    // The product's answers about files, around whatever registry this door
    // was handed (spec 012). They cannot fail to go on: each is put only
    // around an action the registry has, and only once.
    crate::files::answered_by_the_product(&mut api.registry)
        .expect("the product's answers about files go around its file actions");
    // A report a mail carries is drawn by the export, as a download is.
    make_mail_files(&api);
    // And a report sent on a schedule (spec 133), as its person would.
    draw_scheduled_reports(&api);
    // One flood counter and one time limit for every route below (spec 169).
    let guard = crate::guard::Guard::new(api.client_header.clone(), &api.limits);
    // What is about one workspace: the request says which, and waits its turn
    // (`workspaces::one_turn_each`). The dictionaries, the language registry,
    // the API document and the health check belong to no workspace and are
    // answered to anybody.
    let workspace = Router::new()
        .route("/api/v1/surface/{surface}", get(surface))
        .route("/api/v1/action", post(action))
        .route("/api/v1/events", get(events))
        .route("/api/v1/follow", get(follow))
        .route(
            "/api/v1/files",
            post(upload).layer(axum::extract::DefaultBodyLimit::max(
                product().largest_upload(),
            )),
        )
        .route("/api/v1/files/{id}", get(download))
        .route(
            "/api/v1/media",
            post(media_upload).layer(axum::extract::DefaultBodyLimit::max(
                product().largest_media().max(1),
            )),
        )
        .route("/api/v1/media/{id}", get(play))
        .route("/api/v1/export/{surface}", get(export).post(export_a_draft))
        .route("/api/v1/shared/{token}", get(shared))
        .route_layer(axum::middleware::from_fn_with_state(
            api.clone(),
            crate::workspaces::one_turn_each,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            api.clone(),
            crate::lost::answered_when_lost,
        ));
    Router::new()
        .route("/health", get(health))
        // The XML-RPC external API (spec 195). The same guard as `/api/`, and no
        // workspace turn of its own: `version` names no tenant.
        .merge(crate::xmlrpc::routes())
        .route("/api/v1/openapi.json", get(openapi))
        // The language registry (spec 210): anonymous and cacheable, read
        // before anybody signs in.
        .route("/api/v1/languages", get(languages))
        .route("/api/v1/i18n/{language}", get(dictionary))
        .route(
            "/api/v1/i18n/{language}/{screen}",
            get(dictionary_for_screen),
        )
        .merge(workspace)
        .with_state(api)
        .layer(axum::middleware::from_fn_with_state(
            guard,
            crate::guard::check,
        ))
}

/// The error contract on the wire: a code, its parameters and the field it
/// belongs to. Never a sentence, never a stack trace.
#[must_use]
pub struct ApiError(AppError);

impl From<AppError> for ApiError {
    fn from(err: AppError) -> Self {
        Self(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::BAD_REQUEST);
        let mut error = self.0;
        // Busy is a moment, not a fault (spec 141): the caller is told when to
        // ask again, as a rate limit tells it.
        let busy = error.code == "db.busy";
        if status.is_server_error() {
            // The id is in the span, so this line can be found with every other
            // line the same request wrote, including the ones from the database
            // layer that nobody passed it to. The caller is told the code alone;
            // the detail stays here, where an operator reads it.
            tracing::error!(code = %error.code, error = %error, "request failed");
            let mut response =
                (status, Json(serde_json::json!({ "code": error.code }))).into_response();
            if busy {
                response.headers_mut().insert(
                    axum::http::header::RETRY_AFTER,
                    axum::http::HeaderValue::from_static("1"),
                );
            }
            return response;
        }
        // A stranger is told where the product meets them: its front screen,
        // when it has one, rather than the door (spec 029).
        if status == StatusCode::UNAUTHORIZED && error.code == "identity.no_session" {
            if let Some(front) = crate::front_screen() {
                error = error.with("front", front);
            }
            // And the product's own page, when it has one: the client sends
            // a stranger there unless the address asks for the door.
            if let Some(page) = crate::front_page() {
                error = error.with("frontPage", page);
            }
        }
        let mut response = (status, Json(error)).into_response();
        if busy {
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static("1"),
            );
        }
        response
    }
}

mod dispatch;
mod drawn;
mod events;
mod export;
mod files;
mod pages;
mod report;

pub use dispatch::*;
pub use events::*;
pub use export::*;
pub use files::*;
pub use pages::*;
pub use report::*;

pub(crate) use drawn::{drawn, drawn_for};
use events::followable;
use export::takeout_download;
use files::refuse_updating;
use pages::{NOTE, a_door_the_product_opens, at_the_door, is_no_session};
use report::exported_as;
#[cfg(test)]
use {dispatch::language_of, pages::healthy};

#[cfg(test)]
mod tests;
