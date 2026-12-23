//! Which workspace a request is for, and one fair share of the server each
//! (ADR 0026).
//!
//! A session lives in its workspace's own database, so a token cannot say which
//! workspace it belongs to: the request has to, before anything is looked up. A
//! server started with `--tenant` answers for that one workspace at any
//! address, which is self-hosting and is what every server did until this. A
//! server started with `--domain` reads the workspace from the host the
//! request was sent to.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::Semaphore;
use xlarge_platform::db::TenantId;
use xlarge_platform::error::{AppError, Result};

use crate::http::{Api, ApiError};

/// How many requests of one workspace a server works on at once.
///
/// Every workspace has a database connection of its own, so what this bounds
/// is how much of the server's time, and the database's, one workspace can hold
/// at a time: a laboratory importing ten thousand rows slows itself rather than
/// the laboratory next door.
pub const IN_FLIGHT: usize = 16;

/// How long a request waits for its workspace's turn before it is told the
/// workspace is busy, rather than being held until the caller gives up.
pub const WAIT: Duration = Duration::from_secs(10);

/// The turns a workspace keeps for requests with no session of its own — the
/// sign-in door, a portal link, a stranger. Their own few, so sixteen slow
/// requests from somebody with no account cannot hold every turn the
/// workspace's own people need (the phase-3 audit).
pub const STRANGERS: usize = 4;

/// Which workspaces this server answers for.
#[derive(Clone, Debug)]
pub enum Served {
    /// One, whatever address a request arrives at (`--tenant`).
    One(TenantId),
    /// The one the host names: `acme.lab.example` under `lab.example` is
    /// `acme` (`--domain`).
    ByHost { domain: String },
}

impl Served {
    /// The workspace a request names. Nothing is looked up: whether it exists
    /// is asked where it is opened, or by `one_turn_each` first.
    ///
    /// A key is lower case letters, digits and `_`, and a host name has no
    /// `_`, so an address carries a key's `_` as `-`: `acme-back.lab.example`
    /// is the workspace `acme_back`. No key has a `-`, so the two can never be
    /// confused.
    pub fn workspace_of(&self, headers: &HeaderMap) -> Result<TenantId> {
        match self {
            Served::One(tenant) => Ok(tenant.clone()),
            Served::ByHost { domain } => {
                let unknown = || AppError::not_found("workspace.unknown");
                let host = headers
                    .get(axum::http::header::HOST)
                    .and_then(|host| host.to_str().ok())
                    .ok_or_else(unknown)?
                    .to_ascii_lowercase();
                // The port, when there is one. An address in brackets is an
                // IPv6 literal, which names no workspace and is refused below.
                let name = match host.rsplit_once(':') {
                    Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
                    _ => host.as_str(),
                };
                let label = name
                    .strip_suffix(domain.as_str())
                    .and_then(|rest| rest.strip_suffix('.'))
                    .filter(|label| !label.is_empty() && !label.contains('.'))
                    .ok_or_else(unknown)?;
                if label.contains('_') {
                    return Err(unknown());
                }
                TenantId::parse(label.replace('-', "_")).map_err(|_| unknown())
            }
        }
    }

    /// The address a workspace is reached at, for a server that serves many.
    pub fn address_of(&self, tenant: &TenantId) -> Option<String> {
        match self {
            Served::One(_) => None,
            Served::ByHost { domain } => {
                Some(format!("{}.{domain}", tenant.as_str().replace('_', "-")))
            }
        }
    }
}

/// One set of turns per workspace, made the first time the workspace is seen.
///
/// Only for a workspace that exists: `one_turn_each` asks the registry first,
/// so a stranger inventing host names cannot grow this map one name at a time.
#[derive(Clone, Default)]
pub struct Turns(Arc<Mutex<HashMap<String, Arc<Semaphore>>>>);

impl Turns {
    /// A signed-in person's turns, or a stranger's, of one workspace.
    pub fn of(&self, tenant: &TenantId, signed_in: bool) -> Arc<Semaphore> {
        let mut turns = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (key, size) = if signed_in {
            (tenant.as_str().to_string(), IN_FLIGHT)
        } else {
            (format!("{}#strangers", tenant.as_str()), STRANGERS)
        };
        if !turns.contains_key(&key) {
            // Turns nobody is holding are let go as a new workspace arrives:
            // one held by nobody has every permit free, so dropping it loses
            // nothing, and a sandbox removed at the end of its day leaves no
            // entry behind for ever (the phase-3 audit).
            turns.retain(|_, held| Arc::strong_count(held) > 1);
        }
        turns
            .entry(key)
            .or_insert_with(|| Arc::new(Semaphore::new(size)))
            .clone()
    }
}

/// The workspace a request is for, and its turn when the server serves many.
///
/// On a server that serves many, a host naming no workspace is refused here,
/// before any of the workspace's own tables is touched, with the same answer
/// whether the name is malformed or simply nobody's. The bell's stream takes no
/// turn: it is open for as long as a tab is, and sixteen people with the
/// product open would otherwise hold every turn their workspace has.
pub async fn one_turn_each(State(api): State<Api>, request: Request, next: Next) -> Response {
    let tenant = match api.served.workspace_of(request.headers()) {
        Ok(tenant) => tenant,
        Err(err) => return ApiError::from(err).into_response(),
    };
    if matches!(api.served, Served::ByHost { .. }) {
        // A workspace that was deleted — a sandbox whose day is over — has
        // no address any more, and says so the way one that never was does.
        // So does one that is not open — suspended, exported, not yet begun:
        // told apart, a stranger at the address learnt that it exists and
        // how its account stands (the phase-3 audit).
        match xlarge_platform::tenant::get(&api.db, tenant.as_str()).await {
            Ok(record)
                if record.demo_pending != Some(true)
                    && record.state().is_ok_and(|state| state.serves_requests()) => {}
            Ok(_) => {
                return ApiError::from(AppError::not_found("workspace.unknown")).into_response();
            }
            Err(err) if err.code == "tenant.not_found" => {
                return ApiError::from(AppError::not_found("workspace.unknown")).into_response();
            }
            Err(err) => return ApiError::from(err).into_response(),
        }
    }
    // A server for one workspace takes no turns: there is no neighbour to
    // keep it from, and a queue in front of its own work only delays it —
    // measured, when the browser walks that save two hundred rows at once
    // left a sign-in waiting fifteen seconds behind them.
    if matches!(api.served, Served::One(_)) || request.uri().path() == "/api/v1/events" {
        return next.run(request).await;
    }
    // Somebody signed in to this workspace takes one of its people's turns;
    // anybody else, one of the strangers' few. Asked of the session itself,
    // because a header anybody can write is not a session.
    let signed_in = match crate::http::bearer(request.headers()) {
        Some(token) => match api.db.tenant(&tenant).await {
            Ok(handle) => xlarge_platform::identity::authenticate(&handle, token)
                .await
                .is_ok(),
            Err(_) => false,
        },
        None => false,
    };
    let turns = api.turns.of(&tenant, signed_in);
    let Ok(Ok(turn)) = tokio::time::timeout(WAIT, turns.acquire_owned()).await else {
        tracing::warn!(
            tenant = tenant.as_str(),
            in_flight = IN_FLIGHT,
            "a request waited too long for its workspace's turn"
        );
        return ApiError::from(AppError::too_many("workspace.busy")).into_response();
    };
    xlarge_platform::once::with_turn(turn, next.run(request)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turns nobody holds are let go when another workspace arrives, so a
    /// sandbox removed at the end of its day leaves nothing behind; turns
    /// somebody is holding are kept (the phase-3 audit).
    #[test]
    fn turns_nobody_holds_are_let_go() {
        let turns = Turns::default();
        let tenant = |key: &str| TenantId::parse(key).expect("a key");
        let held = turns.of(&tenant("busy"), true);
        drop(turns.of(&tenant("swept"), true));
        drop(turns.of(&tenant("next"), false));
        let keys: Vec<String> = {
            let map = turns.0.lock().expect("the map");
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            keys
        };
        assert_eq!(keys, vec!["busy".to_string(), "next#strangers".to_string()]);
        drop(held);
    }

    fn host(name: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(axum::http::header::HOST, name.parse().expect("a host"));
        headers
    }

    #[test]
    fn the_host_names_the_workspace_under_the_domain_and_nothing_else_does() {
        let served = Served::ByHost {
            domain: "lab.example".into(),
        };
        let named = |name: &str| {
            served
                .workspace_of(&host(name))
                .map(|tenant| tenant.as_str().to_string())
                .map_err(|err| err.code)
        };
        assert_eq!(named("acme.lab.example"), Ok("acme".into()));
        assert_eq!(named("ACME.lab.example:3001"), Ok("acme".into()));
        assert_eq!(named("acme-back.lab.example"), Ok("acme_back".into()));
        for nobody in [
            "lab.example",
            "a.b.lab.example",
            "acme.lab.example.evil.test",
            "acmelab.example",
            "acme_back.lab.example",
            "[::1]:3001",
            "127.0.0.1:3001",
        ] {
            assert_eq!(named(nobody), Err("workspace.unknown".into()), "{nobody}");
        }
        assert_eq!(
            served.address_of(&TenantId::parse("acme_back").expect("a key")),
            Some("acme-back.lab.example".into())
        );

        let one = Served::One(TenantId::parse("acme").expect("a key"));
        assert_eq!(
            one.workspace_of(&host("anything.at.all"))
                .map(|t| t.as_str().to_string())
                .map_err(|err| err.code),
            Ok("acme".to_string())
        );
    }
}
