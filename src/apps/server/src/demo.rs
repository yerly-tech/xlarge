//! The demo's front door: a workspace of one's own (ADR 0026, spec 011).
//!
//! A server started with `--domain lab.example --sandboxes N` answers the bare
//! domain at `/start` and through the original JSON front door. Each visitor
//! takes a prepared sandbox or waits for a fresh one. It has the kind the
//! visitor chose (general business by default, see [`FRONT_DOOR`]), ten
//! minutes to live and an owner account for the visitor. A kind a
//! vertical brings puts its own day's work in through the kind registry
//! (`kinds`, spec 207 step 1.2); this file names no vertical. The visitor is
//! sent to the sandbox's own address already signed in,
//! with the session after `#`. The browser never sends it in a request URL.
//! The edge must not cache or log the redirect's Location header.
//!
//! Before the ten minutes are up the visitor is asked for an e-mail address;
//! the code sent there keeps the sandbox for an hour from handoff.
//! The sweep in the scheduler removes a sandbox when its time is up, and gives
//! its address back: the addresses are `demo-1` to `demo-N`, known in
//! advance, so the edge in front holds a certificate for each.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant, State as TenantState};

use crate::http::{Api, ApiError};
use crate::workspaces::Served;

mod pool;
pub(crate) use pool::scheduled_sweep;

/// The kind a sandbox is made as when the visitor names none, and the kind
/// `admin demo-workspace` makes unless told: a general small business in
/// trade or services, whose day shows sales, customers and suppliers, stock
/// and invoices (spec 207, decided 2026-11-23). A build that
/// does not know it makes its first kind instead.
pub const FRONT_DOOR: &str = "general";

/// The kind a sandbox is made as when none is said: the front door's, where
/// the build knows it.
fn front_door_of(kinds: &[crate::kinds::Preset]) -> String {
    if kinds.iter().any(|kind| kind.key == FRONT_DOOR) {
        return FRONT_DOOR.to_string();
    }
    kinds
        .first()
        .map(|first| first.key.clone())
        .unwrap_or_default()
}

/// What a workspace made for showing is called: a kind a vertical brings
/// names its own, every other kind is the demo of its kind. The general
/// kind is named in the visitor language.
// turkish-on-purpose: the Turkish demo workspace name is what a Turkish visitor reads.
fn demo_name_of(kind: &str, language: &str) -> String {
    if kind == FRONT_DOOR && crate::kinds::own(kind).is_none() {
        return match language {
            "tr" => "Örnek Ticaret",
            "de" => "Beispielhandel",
            _ => "Sample Trading",
        }
        .to_string();
    }
    match crate::kinds::own(kind) {
        Some(own) => own.demo_name().into(),
        None => format!("Demo {}", kind.replace('_', " ")),
    }
}

/// What a general business is shown with beyond its own modules: its books,
/// its deals and its calendar. A business that signs up as one is given the
/// kind's modules alone.
const SHOWN_WITH_GENERAL: [&str; 3] = ["accounting", "crm", "appointment"];

/// The owner about to sow a workspace's day, with the modules that day needs
/// switched on. A server whose plans decide the modules keeps the plan's.
pub(crate) async fn owner_of_the_day(
    db: &Db,
    store: &Store,
    key: &TenantId,
    token: &str,
    kind: &str,
) -> Result<xlarge_platform::context::Ctx> {
    let open = || xlarge_platform::context::Ctx::open(db, store, key.as_str(), token);
    let owner = open().await?;
    if kind != FRONT_DOOR || crate::kinds::own(kind).is_some() || xlarge_platform::plan::on() {
        return Ok(owner);
    }
    let asked = SHOWN_WITH_GENERAL.map(str::to_owned);
    let modules = crate::workspace::owner_modules(db, &asked).await?;
    Box::pin(crate::workspace::add_to_demo(&owner, &modules)).await?;
    // Opened again: a context knows the modules it was opened with.
    open().await
}

/// A workspace with a day's work in it, for trying the product or an agent
/// on one's own machine (spec 036) and for the rehearsals that need one:
/// made as the demo makes a sandbox of this kind, but kept, in use rather
/// than on a trial, and owned by the address given. Its day is the one the
/// kind brings where it brings one, as `admin demo-laboratory` made it
/// before spec 207 step 2.4, so a rehearsal's day stays the day it measured;
/// otherwise the kind's sample data. One that is already there is left as it
/// is. Answers its database.
pub async fn kept(
    db: &Db,
    store: &Store,
    key: &TenantId,
    owner: &str,
    kind: &str,
) -> Result<xlarge_platform::db::Handle> {
    if tenant::get(db, key.as_str()).await.is_ok() {
        return db.tenant(key).await;
    }
    crate::provision_as(
        db,
        NewTenant {
            key: key.as_str().to_string(),
            name: demo_name_of(kind, "tr"),
            timezone: None,
            base_currency: None,
            state: Some(TenantState::Active),
        },
        Some(kind),
        None,
    )
    .await?;
    let handle = db.tenant(key).await?;
    let (password, _) = identity::new_link_secret();
    identity::create_user(
        &handle,
        NewUser {
            email: owner.into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(password.clone()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, owner, &password).await?;
    if let Some(own) = crate::kinds::own(kind) {
        own.a_day(db, store, key, &grant.token, owner).await?;
    } else {
        let ctx = owner_of_the_day(db, store, key, &grant.token, kind).await?;
        crate::samples::sow_for_show(&ctx, kind, "tr").await?;
    }
    tracing::info!(
        tenant = key.as_str(),
        kind,
        "a workspace with a day's work was made"
    );
    Ok(handle)
}

/// How long a sandbox lives with nothing asked of the visitor, in minutes.
pub const FIRST_MINUTES: i64 = 10;

/// How long it lives, from handoff, once the visitor brought back
/// the code sent to their address.
pub const EXTENDED_MINUTES: i64 = 60;

/// How long before the end the visitor is asked for an address, so nobody is
/// cut off half way through a sample.
pub const ASK_BEFORE_MINUTES: i64 = 2;

/// How long a code is good for, and how many wrong ones end it.
pub const CODE_MINUTES: i64 = 10;
pub const CODE_TRIES: u8 = 5;

/// How many codes one sandbox may ask for: a demo is not a way to send mail.
pub const CODES_PER_SANDBOX: u8 = 3;

/// How long a sandbox lives: before an address is given, and after. Server
/// settings, so they change without a release (spec 011).
#[derive(Debug, Clone, Copy)]
pub struct Lifetimes {
    pub first: chrono::Duration,
    pub extended: chrono::Duration,
}

impl Default for Lifetimes {
    fn default() -> Self {
        Self {
            first: chrono::Duration::minutes(FIRST_MINUTES),
            extended: chrono::Duration::minutes(EXTENDED_MINUTES),
        }
    }
}

/// A code on its way to an address, kept in this process: it lives ten
/// minutes, and a server that restarts in between asks the visitor for
/// another.
#[derive(Debug, Clone)]
struct Pending {
    email: String,
    news: bool,
    digest: String,
    until: chrono::DateTime<chrono::Utc>,
    tries: u8,
}

/// How many sandboxes one caller may make in an hour. A demo is a thing a
/// person tries, not a thing a script fills a server with.
pub const PER_CALLER_PER_HOUR: usize = 3;

/// The account a visitor is, in the sandbox that is theirs.
pub const VISITOR: &str = "visitor@example.com";

/// A server that makes sandboxes, and how many it will keep at once.
#[derive(Clone)]
pub struct Demo {
    cap: usize,
    lifetimes: Lifetimes,
    /// Where the operator's privacy and terms pages are, which the front page
    /// and the address form link to (`XLARGE_LEGAL`); none links nowhere.
    legal: Option<String>,
    /// The codes on their way, by sandbox.
    codes: Arc<Mutex<HashMap<String, Pending>>>,
    /// How many codes each sandbox has asked for. Apart from the codes, so a
    /// code used or worn out does not give the sandbox three more; cleared
    /// when the address is given to a new visitor.
    asked_codes: Arc<Mutex<HashMap<String, u8>>>,
    /// When each caller last asked, kept in this process. One server serves
    /// the demo; a limit a second server would double is a limit on a thing
    /// with one server.
    asked: Arc<Mutex<HashMap<String, Vec<chrono::DateTime<chrono::Utc>>>>>,
    pool: Arc<pool::Pool>,
}

impl Demo {
    /// With the lifetimes a server has when it is given none.
    #[cfg(test)]
    pub fn new(cap: usize) -> Self {
        Self::with_lifetimes(cap, Lifetimes::default())
    }

    pub fn with_lifetimes(cap: usize, lifetimes: Lifetimes) -> Self {
        Self {
            cap,
            lifetimes,
            legal: None,
            codes: Arc::default(),
            asked_codes: Arc::default(),
            asked: Arc::default(),
            pool: Arc::default(),
        }
    }

    /// Forget an address's codes and how many it asked for.
    fn forget_codes(&self, key: &str) {
        self.codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(key);
        self.asked_codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(key);
    }

    /// Where the privacy and terms pages are, as a base the pages hang under.
    pub fn with_legal(mut self, legal: Option<String>) -> Self {
        self.legal = notice_of(legal);
        self
    }

    /// The base the privacy and terms pages hang under, when one was set.
    pub fn pages(&self) -> Option<&str> {
        self.legal.as_deref()
    }

    /// Whether this caller may make another one now, counting this one if so.
    fn may_ask(&self, client: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
        let mut asked = self
            .asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let hour_ago = now - chrono::Duration::hours(1);
        asked.retain(|_, times| {
            times.retain(|at| *at > hour_ago);
            !times.is_empty()
        });
        let times = asked.entry(client.to_string()).or_default();
        if times.len() >= PER_CALLER_PER_HOUR {
            return false;
        }
        times.push(now);
        true
    }
}

/// A legal base the pages can hang under: http or https, with no trailing
/// slash. Anything else links nowhere.
pub fn notice_of(legal: Option<String>) -> Option<String> {
    legal
        .map(|url| url.trim().trim_end_matches('/').to_string())
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
}

/// Whether this address is the demo's front door: the bare domain, on a server
/// that makes sandboxes.
fn at_the_front_door(api: &Api, headers: &HeaderMap) -> bool {
    let (Served::ByHost { domain }, Some(_)) = (&api.served, &api.demo) else {
        return false;
    };
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|host| host.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host.as_str(),
    };
    name == domain
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Door {
    front_door: bool,
    /// How long a sandbox lives without an address and with one, in
    /// minutes, which the front page says before anybody presses.
    #[serde(skip_serializing_if = "Option::is_none")]
    minutes: Option<[i64; 2]>,
    /// Where the privacy and terms pages are.
    #[serde(skip_serializing_if = "Option::is_none")]
    legal: Option<String>,
    /// On a sandbox's own address: its clock, so the client can say how long
    /// is left and ask for an address in time (spec 011).
    #[serde(skip_serializing_if = "Option::is_none")]
    sandbox: Option<Clock>,
    /// At the front door: the kinds of business a sandbox can be made as
    /// (spec 132), the build's own kinds first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sectors: Vec<String>,
    /// Every kind's button, sentence, highlights and apps, for the front
    /// page. Sent wherever the door answers, so a page that is not itself the
    /// front door can still read what the page would say.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    offers: Vec<crate::workspace::FrontOffer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clock {
    expires_at: chrono::DateTime<chrono::Utc>,
    /// When to ask for an address; none once the sandbox has its hour.
    ask_at: Option<chrono::DateTime<chrono::Utc>>,
    extended: bool,
}

/// What the client asks first: is this the demo's front door, or a sandbox?
pub async fn door(State(api): State<Api>, headers: HeaderMap) -> Json<Door> {
    let sandbox = match &api.demo {
        Some(demo) => clock_of(&api, demo, &headers).await,
        None => None,
    };
    Json(Door {
        front_door: at_the_front_door(&api, &headers),
        minutes: api.demo.as_ref().map(|demo| {
            [
                demo.lifetimes.first.num_minutes(),
                demo.lifetimes.extended.num_minutes(),
            ]
        }),
        legal: api.legal.clone().or_else(|| {
            api.demo
                .as_ref()
                .and_then(|demo| demo.pages().map(str::to_string))
        }),
        sandbox,
        sectors: if at_the_front_door(&api, &headers) {
            crate::workspace::kinds()
                .map(|kinds| kinds.into_iter().map(|kind| kind.key).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        },
        offers: crate::workspace::front_offers().unwrap_or_default(),
    })
}

/// A sandbox's clock, when the address is one.
async fn clock_of(api: &Api, demo: &Demo, headers: &HeaderMap) -> Option<Clock> {
    let key = api.served.workspace_of(headers).ok()?;
    let (made, ends) = tenant::lifetime_of(&api.db, key.as_str()).await.ok()??;
    let extended = ends - made > demo.lifetimes.first;
    Some(Clock {
        expires_at: ends,
        ask_at: (!extended).then(|| ends - chrono::Duration::minutes(ASK_BEFORE_MINUTES)),
        extended,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sandbox {
    /// Where it is: a host the client puts its own scheme and port in front of.
    host: String,
    /// The visitor's session in it, handed over once.
    session: String,
    expires_at: chrono::DateTime<chrono::Utc>,
}

/// Both entry points use the same sector, sample language and optional
/// additions. The pricing picker names apps, each of which can span modules.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Starting {
    kind: Option<String>,
    language: Option<String>,
    modules: Option<String>,
    apps: Option<String>,
}

impl Starting {
    fn selection(&self) -> Result<Vec<String>> {
        let mut keys = Vec::new();
        if let Some(list) = &self.modules {
            keys.extend(list.split(',').map(|key| key.trim().to_owned()));
        }
        if let Some(list) = &self.apps {
            for key in list.split(',').map(str::trim) {
                let app = xlarge_catalog::apps::catalog()
                    .apps
                    .iter()
                    .find(|app| app.key == key)
                    .ok_or_else(|| AppError::new("sign_up.no_such_app").on_field("apps"))?;
                keys.extend(app.modules.iter().cloned());
            }
        }
        keys.sort_unstable();
        keys.dedup();
        Ok(keys)
    }
}

type Peer = Option<axum::Extension<ConnectInfo<std::net::SocketAddr>>>;

/// Navigation from a separate public site. Never let a preview claim a
/// workspace or a cache repeat the redirect with another visitor's session.
pub(crate) async fn visit(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Peer,
    axum::extract::Query(asked): axum::extract::Query<Starting>,
) -> std::result::Result<impl axum::response::IntoResponse, ApiError> {
    if ["purpose", "sec-purpose"].iter().any(|name| {
        headers
            .get(*name)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("prefetch"))
    }) {
        return Err(AppError::new("action.bad_input").into());
    }
    let made = open(api, &headers, peer, asked).await?;
    let url = format!("https://{}/#session={}", made.host, made.session);
    Ok((
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        axum::response::Redirect::to(&url),
    ))
}

/// The original JSON front door.
pub async fn start(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Peer,
    body: axum::body::Bytes,
) -> std::result::Result<Json<Sandbox>, ApiError> {
    let asked = if body.iter().all(u8::is_ascii_whitespace) {
        Starting::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| AppError::new("action.bad_input"))?
    };
    Ok(Json(open(api, &headers, peer, asked).await?))
}

async fn open(api: Api, headers: &HeaderMap, peer: Peer, asked: Starting) -> Result<Sandbox> {
    let demo = api
        .demo
        .clone()
        .filter(|_| at_the_front_door(&api, headers))
        .ok_or_else(|| AppError::not_found("demo.not_here"))?;
    let kinds = crate::workspace::kinds()?;
    let selected = asked.selection()?;
    let kind = asked.kind.unwrap_or_else(|| front_door_of(&kinds));
    if !kinds.iter().any(|known| known.key == kind) {
        return Err(AppError::new("demo.no_such_sector").with("kind", kind));
    }
    let language = match asked.language.as_deref() {
        Some("en") => "en",
        Some("de") => "de",
        _ => "tr",
    };
    let client = xlarge_door::http::caller(
        api.client_header.as_ref(),
        headers,
        peer.map(|axum::Extension(ConnectInfo(at))| at),
    )
    .await;
    if !demo.may_ask(&client, api.db.clock().now()) {
        return Err(AppError::too_many("demo.too_many").with("most", PER_CALLER_PER_HOUR));
    }
    let modules = crate::workspace::owner_modules(&api.db, &selected).await?;
    if let Some(key) = selected
        .iter()
        .find(|key| xlarge_platform::entitlement::is_held_back(key))
    {
        return Err(AppError::not_found("workspace.no_such_module").with("module", key));
    }
    // Finish the handoff (or clean up) even if the browser disconnects.
    tokio::spawn(async move {
        demo.checkout(&api, pool::Choice { kind, language }, &modules)
            .await
    })
    .await
    .map_err(|_| AppError::internal("tenant.not_created"))?
}

/// The first of the demo's addresses, `demo_1` to `demo_N`, that no open
/// sandbox holds (spec 011). Known in advance, so the edge holds a
/// certificate for each; nothing keeps a sandbox from a stranger but its
/// session, which is in its visitor's browser alone, and a password nobody is
/// told.
fn free_address(open: &[String], cap: usize) -> Option<TenantId> {
    (1..=cap)
        .map(|n| format!("demo_{n}"))
        .find(|key| !open.contains(key))
        .and_then(|key| TenantId::parse(key).ok())
}

/// The people of every sandbox beside its visitor, one a role, whom the
/// visitor switches to inside it (spec 132): the owner is the visitor.
pub const ROLE_PEOPLE: [(Role, &str, &str); 3] = [
    (Role::Manager, "manager.demo@example.com", "Manager"),
    (Role::Operator, "operator.demo@example.com", "Operator"),
    (Role::Staff, "staff.demo@example.com", "Staff"),
];

/// Prepare the day's work without starting the visitor clock.
async fn prepare(db: &Db, store: &Store, key: &TenantId, kind: &str, language: &str) -> Result<()> {
    crate::provision_as(
        db,
        NewTenant {
            key: key.as_str().to_string(),
            name: demo_name_of(kind, language),
            timezone: None,
            base_currency: None,
            state: Some(TenantState::Trial),
        },
        Some(kind),
        None,
    )
    .await?;
    let handle = db.tenant(key).await?;
    // A password nobody is told: the session is how the visitor comes in, and
    // the sandbox is gone before a password would matter.
    let (password, _) = identity::new_link_secret();
    identity::create_user(
        &handle,
        NewUser {
            email: VISITOR.into(),
            name: "Visitor".into(),
            role: Role::Owner,
            password: Some(password.clone()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, VISITOR, &password).await?;
    for (role, email, name) in ROLE_PEOPLE {
        let (password, _) = identity::new_link_secret();
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: name.into(),
                role,
                password: Some(password),
            },
        )
        .await?;
    }
    // A kind a vertical brings puts its own day's work in first.
    if let Some(own) = crate::kinds::own(kind) {
        own.a_day(db, store, key, &grant.token, VISITOR).await?;
    }
    let owner = owner_of_the_day(db, store, key, &grant.token, kind).await?;
    crate::samples::sow_for_show(&owner, kind, language).await?;
    // Open to agents outside, so the visitor can add it to Claude and ask it
    // about the day (spec 036, ADR 0035); answered only where the demo's
    // server offers connectors at all.
    xlarge_platform::connector::open_for_the_demo(&handle).await?;
    identity::revoke_token(&handle, &grant.token).await
}

/// Remove every workspace whose last day has passed: its database, its files,
/// and its place in the registry marked deleted, as `tenant delete` does. Said
/// in the log, because the workspace's own chain goes with it.
pub async fn sweep(db: &Db, store: &Store) -> Result<usize> {
    let mut removed = 0;
    for key in tenant::expired(db, db.clock().now()).await? {
        match tenant::delete(db, store, &key).await {
            Ok(_) => {
                tracing::warn!(
                    tenant = key.as_str(),
                    "a workspace's last day had passed; it was removed"
                );
                // A sandbox's address is given back (spec 011).
                if let Err(err) = tenant::release_sandbox(db, &key).await {
                    tracing::error!(tenant = key.as_str(), error = %err, "a removed sandbox's address could not be given back");
                }
                removed += 1;
            }
            Err(err) => {
                tracing::error!(tenant = key.as_str(), error = %err, "a workspace past its last day could not be removed");
            }
        }
    }
    // And the addresses visitors gave, a year on (spec 011).
    let forgotten = xlarge_platform::leads::sweep(db, db.clock().now()).await?;
    if forgotten > 0 {
        tracing::info!(forgotten, "demo addresses a year old were removed");
    }
    Ok(removed)
}

/// What a visitor sends to keep their sandbox: an address, and whether
/// they want news about XL as well as the code.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Asking {
    email: String,
    #[serde(default)]
    news: bool,
}

/// The code they brought back.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bringing {
    code: String,
}

/// The sandbox a request is for, and that it comes from the visitor in it:
/// the address names the sandbox, and the session says it is theirs.
async fn visitor_in(api: &Api, headers: &HeaderMap) -> Result<(Demo, TenantId)> {
    let demo = api
        .demo
        .clone()
        .ok_or_else(|| AppError::not_found("demo.not_here"))?;
    let key = api.served.workspace_of(headers)?;
    if tenant::lifetime_of(&api.db, key.as_str()).await?.is_none() {
        return Err(AppError::not_found("demo.not_a_sandbox"));
    }
    let token = crate::http::bearer(headers)
        .ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
    let handle = api.db.tenant(&key).await?;
    // A ticket for listening or a connector's token is not the visitor: it
    // switches nobody and ends no sandbox.
    identity::authenticate_session(&handle, token).await?;
    Ok((demo, key))
}

/// Who a visitor switches to inside their sandbox (spec 132).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Switching {
    role: String,
}

/// The new session, for the client to carry from now on.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Switched {
    session: String,
    role: String,
}

/// The visitor becomes the sandbox's person of another role (spec 132): a
/// new session for them, and the one that asked ended. Only through the
/// sandbox's own door, by the visitor in it.
pub async fn switch(
    State(api): State<Api>,
    headers: HeaderMap,
    Json(asked): Json<Switching>,
) -> std::result::Result<Json<Switched>, ApiError> {
    let (_demo, key) = visitor_in(&api, &headers).await?;
    let email = match asked.role.as_str() {
        "owner" => VISITOR,
        role => ROLE_PEOPLE
            .iter()
            .find(|(of, _, _)| of.as_str() == role)
            .map(|(_, email, _)| *email)
            .ok_or_else(|| AppError::new("demo.no_such_role").with("role", role))?,
    };
    let handle = api.db.tenant(&key).await?;
    let user = identity::get_user(&handle, email).await?;
    let grant = match identity::sign_in_vouched_for(&handle, &user).await? {
        identity::Opened::Session(grant) => grant,
        identity::Opened::Waiting(_) => return Err(AppError::internal("demo.second_step").into()),
    };
    if let Some(token) = crate::http::bearer(&headers) {
        identity::revoke_token(&handle, token).await?;
    }
    Ok(Json(Switched {
        session: grant.token,
        role: asked.role,
    }))
}

/// The visitor ends their sandbox at once (spec 132): its workspace and its
/// files removed as the sweep would at its last moment, its address given
/// back; nothing outside it is touched.
pub async fn end(
    State(api): State<Api>,
    headers: HeaderMap,
) -> std::result::Result<Json<serde_json::Value>, ApiError> {
    let demo = api
        .demo
        .as_ref()
        .ok_or_else(|| AppError::not_found("demo.not_here"))?;
    let _guard = demo.pool.removing.lock().await;
    let (_, key) = visitor_in(&api, &headers).await?;
    tenant::delete(&api.db, &api.files, key.as_str()).await?;
    tenant::release_sandbox(&api.db, key.as_str()).await?;
    demo.pool.refill.notify_one();
    tracing::info!(tenant = key.as_str(), "a visitor ended their sandbox");
    Ok(Json(serde_json::json!({ "ended": true })))
}

/// Whether text is shaped like an address: one `@`, something on each side,
/// a dot after it, no spaces. The mail server is the judge of the rest.
pub(crate) fn looks_like_an_address(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && text.len() <= 254
        && !text.chars().any(char::is_whitespace)
}

/// Send a code to the address a visitor gave, to keep their sandbox.
pub async fn ask_code(
    State(api): State<Api>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> std::result::Result<Json<serde_json::Value>, ApiError> {
    let (demo, key) = visitor_in(&api, &headers).await?;
    let asking: Asking = xlarge_platform::wire::read(body)?;
    let email = asking.email.trim().to_lowercase();
    if !looks_like_an_address(&email) {
        return Err(AppError::new("field.not_an_email").on_field("email").into());
    }
    let now = api.db.clock().now();
    let code = identity::six_digits();
    {
        let mut asked = demo
            .asked_codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let so_far = asked.entry(key.as_str().to_string()).or_default();
        if *so_far >= CODES_PER_SANDBOX {
            return Err(AppError::too_many("demo.too_many_codes")
                .with("most", CODES_PER_SANDBOX)
                .into());
        }
        *so_far += 1;
    }
    {
        let mut codes = demo
            .codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        codes.insert(
            key.as_str().to_string(),
            Pending {
                email: email.clone(),
                news: asking.news,
                digest: identity::digest_of(&code),
                until: now + chrono::Duration::minutes(CODE_MINUTES),
                tries: 0,
            },
        );
    }
    deliver(&email, &code);
    Ok(Json(
        serde_json::json!({ "sent": true, "minutes": CODE_MINUTES }),
    ))
}

/// Keep the sandbox for its hour, with the code the visitor brought back,
/// and keep the address they gave.
pub async fn extend(
    State(api): State<Api>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> std::result::Result<Json<serde_json::Value>, ApiError> {
    let (demo, key) = visitor_in(&api, &headers).await?;
    let bringing: Bringing = xlarge_platform::wire::read(body)?;
    let now = api.db.clock().now();
    let taken = {
        let mut codes = demo
            .codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(pending) = codes.get_mut(key.as_str()) else {
            return Err(AppError::new("demo.no_code").on_field("code").into());
        };
        if pending.until < now {
            codes.remove(key.as_str());
            return Err(AppError::new("demo.code_expired").on_field("code").into());
        }
        if identity::digest_of(bringing.code.trim()) != pending.digest {
            pending.tries += 1;
            if pending.tries >= CODE_TRIES {
                codes.remove(key.as_str());
                return Err(AppError::new("demo.code_used_up").on_field("code").into());
            }
            return Err(AppError::new("demo.wrong_code").on_field("code").into());
        }
        let taken = pending.clone();
        codes.remove(key.as_str());
        taken
    };
    let (made, _) = tenant::lifetime_of(&api.db, key.as_str())
        .await?
        .ok_or_else(|| AppError::not_found("demo.not_a_sandbox"))?;
    let ends = made + demo.lifetimes.extended;
    tenant::expire_at(&api.db, key.as_str(), ends).await?;
    xlarge_platform::leads::keep(&api.db, &taken.email, taken.news).await?;
    tracing::info!(tenant = key.as_str(), %ends, "a demo sandbox was kept for its hour");
    Ok(Json(serde_json::json!({ "expiresAt": ends })))
}

/// The codes sent, in a test: the one place a code is seen outside its mail.
#[cfg(test)]
pub(crate) static SENT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Send a code where the visitor asked, in every language the product speaks,
/// from the address the server was given (`XLARGE_MAIL_FROM`).
fn deliver(email: &str, code: &str) {
    #[cfg(test)]
    SENT.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((email.to_string(), code.to_string()));
    if xlarge_platform::mail::configured() {
        let minutes = CODE_MINUTES.to_string();
        let params = [("code", code), ("minutes", minutes.as_str())];
        xlarge_platform::mail::send_later(
            email.to_string(),
            xlarge_platform::i18n::in_every_language("demo.code.subject", &[])
                .replace("\n\n---\n\n", " / "),
            xlarge_platform::i18n::in_every_language("demo.code.body", &params),
        );
        return;
    }
    deliver_nowhere(code);
}

/// Where a code goes with no mailer: the same two gates a sign-in code has
/// (`auth.rs`), so a release build never writes one to a log.
#[cfg(debug_assertions)]
pub(crate) fn deliver_nowhere(code: &str) {
    deliver_nowhere_as("demo", code);
}

/// The same, for a code of another kind (`sign_up.rs`), named in the line.
#[cfg(debug_assertions)]
pub(crate) fn deliver_nowhere_as(what: &str, code: &str) {
    if std::env::var_os("XLARGE_CODE_TO_LOG").is_some() {
        tracing::warn!(code, what, "a code (development delivery)");
    } else {
        tracing::info!(
            what,
            "a code was made and there is no mailer; set XLARGE_CODE_TO_LOG to see it"
        );
    }
}

#[cfg(not(debug_assertions))]
pub(crate) fn deliver_nowhere(code: &str) {
    deliver_nowhere_as("demo", code);
}

#[cfg(not(debug_assertions))]
pub(crate) fn deliver_nowhere_as(what: &str, _code: &str) {
    tracing::info!(
        what,
        "a code was made and this build has nothing to deliver it with"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_general_demo_is_named_in_its_language() {
        // turkish-on-purpose: the Turkish demo workspace name is what a Turkish visitor reads.
        assert_eq!(demo_name_of(FRONT_DOOR, "tr"), "Örnek Ticaret");
        assert_eq!(demo_name_of(FRONT_DOOR, "en"), "Sample Trading");
        assert_eq!(demo_name_of(FRONT_DOOR, "de"), "Beispielhandel");
    }
}
