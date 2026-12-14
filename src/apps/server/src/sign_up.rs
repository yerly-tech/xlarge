//! Signing up for the hosted service with an email address (spec 084).
//!
//! A server started with a domain, the operator's legal pages
//! (`XLARGE_LEGAL`) and the version of the terms a person accepts
//! (`XLARGE_SIGN_UP_TERMS`) answers sign-ups at its bare domain: the front
//! page's form posts there, and the edge sends that one path to this server
//! when the front page itself is the demo's. The hosted service runs plans
//! (`XLARGE_PLANS=on`) and needs no free list: each new business starts a
//! trial. A server with no plan also needs a free list
//! (`XLARGE_FREE_MODULES`); the two are never set together.
//!
//! A person gives an address, a tax number, the company's name, the workspace's name
//! (its address, `<name>.<domain>`) and, if they like, its kind of business,
//! and accepts the terms and the privacy notice by their version. An address
//! at a throwaway service is refused before any code is sent; so
//! is a name that is taken, a second workspace for one address, a fourth for
//! one company domain and a day that is full. A code goes to the address; when
//! it comes back the workspace is made as its kind with the trial's apps, or
//! the free modules where there are no plans, its owner is the address, and
//! the person is sent to its own address already signed in, with the session
//! after `#`, as the demo does (`demo.rs`).

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use xlarge_platform::db::TenantId;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Opened, Role};
use xlarge_platform::sign_up::{self as kept, Asked, Limits};
use xlarge_platform::tenant::{self, NewTenant, State as TenantState};

use crate::http::{Api, ApiError};
use crate::workspaces::Served;

/// How long a code is good for, and how many wrong ones end it.
pub const CODE_MINUTES: i64 = 10;
pub const CODE_TRIES: u8 = 5;

/// How many codes one caller may ask for in an hour, and one address: a form
/// that sends mail is not a way to send mail.
pub const PER_CALLER_PER_HOUR: usize = 5;
pub const PER_ADDRESS_PER_HOUR: usize = 3;

/// The names a workspace may not take: the service's own, and the demo's.
const RESERVED: [&str; 34] = [
    "www", "api", "app", "admin", "demo", "mail", "smtp", "imap", "xl", "yerly", "help", "status",
    "docs", "edge", "hosted", "console", "konsol", "support", "team", "test", "dev", "static",
    "assets", "cdn", "auth", "login", "signup", "sign-up", "billing", "portal", "root", "system",
    "ns1", "ns2",
];

fn domains(list: &'static str) -> BTreeSet<&'static str> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

static FREE_MAIL: LazyLock<BTreeSet<&str>> =
    LazyLock::new(|| domains(include_str!("../free-mail/free.txt")));
static THROWAWAY: LazyLock<BTreeSet<&str>> =
    LazyLock::new(|| domains(include_str!("../free-mail/throwaway.txt")));

pub fn free_mail(domain: &str) -> bool {
    listed(domain, &FREE_MAIL)
}

/// A listed service includes its subdomains.
fn listed(domain: &str, services: &BTreeSet<&str>) -> bool {
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let mut rest = domain.as_str();
    loop {
        if services.contains(rest) {
            return true;
        }
        match rest.split_once('.') {
            Some((_, parent)) if parent.contains('.') => rest = parent,
            _ => return false,
        }
    }
}

/// Use the same offline VKN and TCKN checks as the partners module.
fn tax_number(country: &str, given: &str) -> Result<String> {
    let value = given.trim();
    if country == "tr" {
        let digits = value.replace(['-', '.'], "");
        return xlarge_module_partners::actions::tax_number_checked(Some(digits))
            .ok()
            .flatten()
            .ok_or_else(|| AppError::new("sign_up.bad_tr_tax").on_field("taxNumber"));
    }
    if !(4..=20).contains(&value.chars().count()) {
        return Err(AppError::new("sign_up.bad_tax").on_field("taxNumber"));
    }
    Ok(value.to_owned())
}

type MailLookup = Arc<dyn Fn(String) -> futures::future::BoxFuture<'static, bool> + Send + Sync>;

/// A workspace's name as a person writes it, `acme-lab`, to its key,
/// `acme_lab`: lower-case letters, digits and single hyphens, three to thirty,
/// starting with a letter and ending with no hyphen, and none of the service's
/// own names.
pub fn workspace_key(name: &str) -> Result<TenantId> {
    let name = name.trim().to_ascii_lowercase();
    let refused = || AppError::new("sign_up.bad_name").on_field("workspace");
    let shaped = (3..=30).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !shaped {
        return Err(refused());
    }
    if RESERVED.contains(&name.as_str()) || name.starts_with("demo-") {
        return Err(AppError::new("sign_up.name_taken").on_field("workspace"));
    }
    TenantId::parse(name.replace('-', "_")).map_err(|_| refused())
}

/// A code on its way to an address, kept in this process: a server that
/// restarts in between asks the person for another.
#[derive(Debug, Clone)]
struct Pending {
    asked: Asked,
    name: String,
    company: String,
    kind: Option<String>,
    /// Only Turkey has an accounting package in this build.
    country: Option<String>,
    /// The apps the trial turns on first. Empty when this server has no plans.
    apps: Vec<String>,
    /// `tr`, `en` or `de`: the language the trial's mail is written in.
    language: String,
    digest: String,
    until: chrono::DateTime<chrono::Utc>,
    tries: u8,
}

/// A server that takes sign-ups.
#[derive(Clone)]
pub struct SignUp {
    /// The version of the terms and the privacy notice a person accepts.
    terms: String,
    /// Where the operator's privacy and terms pages are.
    legal: String,
    limits: Limits,
    accepts_mail: MailLookup,
    /// The codes on their way, by address.
    codes: Arc<Mutex<HashMap<String, Pending>>>,
    /// When each caller, and each address, last asked for a code.
    asked: Arc<Mutex<HashMap<String, Vec<chrono::DateTime<chrono::Utc>>>>>,
    /// One workspace made at a time on this server; the database's turn
    /// (`xlarge_platform::sign_up::RESERVE`) holds the limits across servers.
    making: Arc<tokio::sync::Mutex<()>>,
    /// Plans allow a trial for each new business without a free list.
    plans: bool,
}

impl SignUp {
    pub fn new(terms: String, legal: String, per_day: i64) -> Self {
        Self {
            terms: terms.trim().to_string(),
            legal: legal.trim().trim_end_matches('/').to_string(),
            limits: Limits {
                per_day,
                ..Limits::default()
            },
            accepts_mail: Arc::new(|domain| {
                Box::pin(async move { xlarge_platform::dns_txt::accepts_mail(&domain).await })
            }),
            codes: Arc::default(),
            asked: Arc::default(),
            making: Arc::default(),
            plans: false,
        }
    }

    #[cfg(any(test, debug_assertions))]
    #[must_use]
    pub fn with_mail_lookup(mut self, lookup: MailLookup) -> Self {
        self.accepts_mail = lookup;
        self
    }

    /// This server gives each workspace a plan, with one trial per business.
    #[must_use]
    pub fn with_plans(mut self, plans: bool) -> Self {
        self.plans = plans;
        self
    }

    /// Whether this caller, and this address, may have another code now,
    /// counting it if so.
    fn may_ask(&self, client: &str, email: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
        let mut asked = self
            .asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let hour_ago = now - chrono::Duration::hours(1);
        asked.retain(|_, times| {
            times.retain(|at| *at > hour_ago);
            !times.is_empty()
        });
        let by_caller = asked.get(client).map_or(0, Vec::len);
        let by_address = asked.get(&format!("@{email}")).map_or(0, Vec::len);
        if by_caller >= PER_CALLER_PER_HOUR || by_address >= PER_ADDRESS_PER_HOUR {
            return false;
        }
        asked.entry(client.to_string()).or_default().push(now);
        asked.entry(format!("@{email}")).or_default().push(now);
        true
    }

    /// The apps kept with this address's code, while the code is still waiting.
    /// Only the sign-up walk reads this. The code request's answer does not.
    #[cfg(test)]
    pub(crate) fn apps_waiting(&self, email: &str) -> Option<Vec<String>> {
        let codes = self
            .codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        codes
            .get(&email.trim().to_lowercase())
            .map(|pending| pending.apps.clone())
    }
}

/// Drop a price the browser sent. The keys of the pick stay.
fn drop_a_price(mut body: serde_json::Value) -> serde_json::Value {
    let Some(object) = body.as_object_mut() else {
        return body;
    };
    for key in [
        "price",
        "currency",
        "version",
        "priceVersion",
        "price_version",
    ] {
        object.remove(key);
    }
    body
}

/// Whether a request came to the bare domain of a server that takes
/// sign-ups.
fn here<'a>(api: &'a Api, headers: &HeaderMap) -> Result<&'a SignUp> {
    let missing = || AppError::not_found("sign_up.not_here");
    let (Served::ByHost { domain }, Some(sign_up)) = (&api.served, &api.sign_up) else {
        return Err(missing());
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
    if name != domain {
        return Err(missing());
    }
    Ok(sign_up)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    /// The version of the terms and the privacy notice the form accepts.
    terms: String,
    /// Where they are: `…/terms/` and `…/privacy/` under it.
    legal: String,
    /// The domain a workspace's address ends in.
    domain: String,
    /// The kinds of business a workspace may be made as.
    kinds: Vec<String>,
    /// Whether today's new workspaces are all made: come back tomorrow.
    full: bool,
    minutes: i64,
    /// Plans are on. Absent when they are not, so a server of one's own
    /// answers the form it always did.
    #[serde(skip_serializing_if = "is_false")]
    plans: bool,
    /// How many apps a trial turns on at the start.
    #[serde(skip_serializing_if = "Option::is_none")]
    app_limit: Option<usize>,
    /// Each kind's apps, already capped, in the order they arrive ticked.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind_apps: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// The catalog, so the form can tick apps by hand.
    #[serde(skip_serializing_if = "Option::is_none")]
    apps: Option<Vec<AppBrief>>,
}

#[derive(Serialize)]
struct AppBrief {
    key: String,
    edition: String,
    /// The catalog's name in the three languages. The form shows that, not a
    /// dictionary code: `app.{key}.name` is not a code this product defines.
    name: xlarge_catalog::apps::Text,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// What the front page's form needs, asked first.
///
/// A server that takes no sign-ups (`XLARGE_SIGN_UP_TERMS` unset) answers
/// 200 with `closed: true`. The page then says how to reach the company and
/// draws no form. Posting still finds nothing here, so sign-up stays closed.
/// A server that does take sign-ups still answers 404 away from its bare domain.
pub async fn about(
    State(api): State<Api>,
    headers: HeaderMap,
) -> std::result::Result<axum::response::Response, ApiError> {
    if api.sign_up.is_none() {
        return Ok(Json(serde_json::json!({ "closed": true })).into_response());
    }
    let sign_up = here(&api, &headers)?;
    let Served::ByHost { domain } = &api.served else {
        return Err(AppError::not_found("sign_up.not_here").into());
    };
    let kinds = crate::workspace::kinds()?;
    let (app_limit, kind_apps, apps) = if sign_up.plans {
        let mut kind_apps = std::collections::BTreeMap::new();
        for kind in &kinds {
            kind_apps.insert(
                kind.key.clone(),
                xlarge_catalog::apps::apps_in_order(&kind.modules),
            );
        }
        let apps = xlarge_catalog::apps::catalog()
            .apps
            .iter()
            .map(|app| AppBrief {
                key: app.key.clone(),
                edition: app.edition.clone(),
                name: app.name.clone(),
            })
            .collect();
        (
            Some(xlarge_catalog::apps::AT_THE_START),
            Some(kind_apps),
            Some(apps),
        )
    } else {
        (None, None, None)
    };
    Ok(Json(About {
        terms: sign_up.terms.clone(),
        legal: sign_up.legal.clone(),
        domain: domain.clone(),
        kinds: kinds.into_iter().map(|kind| kind.key).collect(),
        full: kept::today(&api.db).await? >= sign_up.limits.per_day,
        minutes: CODE_MINUTES,
        plans: sign_up.plans,
        app_limit,
        kind_apps,
        apps,
    })
    .into_response())
}

/// What a person sends to sign up.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Asking {
    email: String,
    #[serde(default)]
    name: String,
    company: String,
    workspace: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    tax_number: String,
    #[serde(default)]
    accept_no_trial: bool,
    /// Tax jurisdiction. Only Turkey also selects an accounting package.
    #[serde(default)]
    country: String,
    /// Apps ticked by hand. Absent, and a kind's own apps are used. Present
    /// and empty is the core only. Ignored when this server has no plans.
    #[serde(default)]
    apps: Option<Vec<String>>,
    /// The language the form is showing, kept for the trial's mail.
    #[serde(default)]
    language: Option<String>,
    /// The version of the terms the person accepted; none is not accepting.
    #[serde(default)]
    terms: String,
}

/// The code they brought back, and the address it went to.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bringing {
    email: String,
    code: String,
}

/// Send a code to an address, once everything else about the sign-up
/// is known to be possible.
pub async fn ask_code(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<std::net::SocketAddr>>>,
    Json(body): Json<serde_json::Value>,
) -> std::result::Result<Json<serde_json::Value>, ApiError> {
    let sign_up = here(&api, &headers)?.clone();
    // A price, a currency or a list version is dropped. The published list
    // is the only price (spec 173). Any other unknown field is still refused.
    let asking: Asking = xlarge_platform::wire::read(drop_a_price(body))?;
    let email = asking.email.trim().to_lowercase();
    if !crate::demo::looks_like_an_address(&email) {
        return Err(AppError::new("field.not_an_email").on_field("email").into());
    }
    let (local, domain) = email.split_once('@').unwrap_or_default();
    if listed(domain, &THROWAWAY) {
        return Err(AppError::new("sign_up.disposable")
            .with("domain", domain)
            .on_field("email")
            .into());
    }
    let company = asking.company.trim().to_string();
    if company.is_empty() || company.chars().count() > 120 {
        return Err(AppError::new("sign_up.no_company")
            .on_field("company")
            .into());
    }
    let name = match asking.name.trim() {
        "" => local.to_string(),
        given => given.chars().take(120).collect(),
    };
    let key = workspace_key(&asking.workspace)?;
    let kind = asking
        .kind
        .map(|kind| kind.trim().to_string())
        .filter(|kind| !kind.is_empty());
    if let Some(chosen) = &kind
        && !crate::workspace::kinds()?
            .iter()
            .any(|known| &known.key == chosen)
    {
        return Err(crate::kinds::no_such(chosen).on_field("kind").into());
    }
    if asking.terms.trim() != sign_up.terms {
        return Err(AppError::new("sign_up.terms").on_field("terms").into());
    }
    let jurisdiction = asking.country.trim().to_ascii_lowercase();
    if jurisdiction != "other"
        && !(jurisdiction.len() == 2 && jurisdiction.bytes().all(|b| b.is_ascii_lowercase()))
    {
        return Err(AppError::new("country.unknown")
            .with("country", jurisdiction)
            .on_field("country")
            .into());
    }
    let tax_number = tax_number(&jurisdiction, &asking.tax_number)?;
    let country = (jurisdiction == xlarge_platform::country::PACKAGE).then_some(jurisdiction);
    let (apps, language) = if sign_up.plans {
        let apps = crate::workspace::trial_selection(kind.as_deref(), asking.apps.as_deref())?;
        let language = xlarge_platform::plan::normalize_language(asking.language.as_deref());
        (apps, language)
    } else {
        (Vec::new(), "tr".into())
    };
    let asked = Asked {
        tenant: key.as_str().to_string(),
        email: email.clone(),
        domain: domain.to_string(),
        free_mail: free_mail(domain),
        tax_number,
        plans: sign_up.plans,
        terms: sign_up.terms.clone(),
    };
    // Taken, too many or the day full: said before anybody waits for a mail.
    let trial = kept::could(&api.db, &asked, sign_up.limits).await?;
    let client = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|axum::Extension(ConnectInfo(at))| at),
    )
    .await;
    let now = api.db.clock().now();
    if !sign_up.may_ask(&client, &email, now) {
        return Err(AppError::too_many("sign_up.too_many").into());
    }
    if !(sign_up.accepts_mail)(domain.to_string()).await {
        return Err(AppError::new("sign_up.no_mail")
            .with("domain", domain)
            .on_field("email")
            .into());
    }
    if sign_up.plans && !trial && !asking.accept_no_trial {
        return Err(AppError::new("sign_up.no_trial").into());
    }
    let code = identity::six_digits();
    sign_up
        .codes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            email.clone(),
            Pending {
                asked,
                name,
                company,
                kind,
                country,
                apps,
                language,
                digest: identity::digest_of(&code),
                until: now + chrono::Duration::minutes(CODE_MINUTES),
                tries: 0,
            },
        );
    deliver(&email, &code);
    Ok(Json(
        serde_json::json!({ "sent": true, "minutes": CODE_MINUTES }),
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    /// Where the workspace is: a host the client puts its own scheme and port
    /// in front of.
    host: String,
    /// Its owner's session, handed over once.
    session: String,
}

/// Make the workspace, with the code the person brought back.
pub async fn make(
    State(api): State<Api>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> std::result::Result<Json<Made>, ApiError> {
    let sign_up = here(&api, &headers)?.clone();
    let bringing: Bringing = xlarge_platform::wire::read(body)?;
    let email = bringing.email.trim().to_lowercase();
    let now = api.db.clock().now();
    let pending = {
        let mut codes = sign_up
            .codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(pending) = codes.get_mut(&email) else {
            return Err(AppError::new("sign_up.no_code").on_field("code").into());
        };
        if pending.until < now {
            codes.remove(&email);
            return Err(AppError::new("sign_up.code_expired")
                .on_field("code")
                .into());
        }
        if identity::digest_of(bringing.code.trim()) != pending.digest {
            pending.tries += 1;
            if pending.tries >= CODE_TRIES {
                codes.remove(&email);
                return Err(AppError::new("sign_up.code_used_up")
                    .on_field("code")
                    .into());
            }
            return Err(AppError::new("sign_up.wrong_code").on_field("code").into());
        }
        let taken = pending.clone();
        codes.remove(&email);
        taken
    };
    let one_at_a_time = sign_up.making.lock().await;
    let trial = kept::reserve(&api.db, &pending.asked, sign_up.limits).await?;
    let made = match open(&api, &pending, trial).await {
        Ok(made) => made,
        Err(err) => {
            tracing::error!(tenant = pending.asked.tenant, code = %err.code, "a signed-up workspace could not be made");
            if let Err(released) = kept::release(&api.db, &pending.asked.tenant).await {
                tracing::error!(code = %released.code, "its place could not be given back");
            }
            return Err(err.into());
        }
    };
    drop(one_at_a_time);
    Ok(Json(made))
}

/// The workspace made as its kind with the free modules, its owner the
/// address, the terms written in its own chain, and its owner signed in.
async fn open(api: &Api, pending: &Pending, trial: bool) -> Result<Made> {
    let key = TenantId::parse(&pending.asked.tenant)?;
    if trial {
        crate::provision_trial(
            &api.db,
            NewTenant {
                key: key.as_str().to_string(),
                name: pending.company.clone(),
                timezone: None,
                base_currency: None,
                state: Some(TenantState::Trial),
            },
            pending.kind.as_deref(),
            pending.country.as_deref(),
            &pending.apps,
            &pending.language,
        )
        .await?;
    } else {
        crate::admin::provision_with_plan(
            &api.db,
            NewTenant {
                key: key.as_str().to_string(),
                name: pending.company.clone(),
                timezone: None,
                base_currency: None,
                state: Some(TenantState::Active),
            },
            pending.kind.as_deref(),
            pending.country.as_deref(),
            pending.asked.plans,
        )
        .await?;
    }
    let handle = api.db.tenant(&key).await?;
    let owner = identity::create_user(
        &handle,
        NewUser {
            email: pending.asked.email.clone(),
            name: pending.name.clone(),
            role: Role::Owner,
            password: None,
        },
    )
    .await?;
    // What the owner accepted, in the workspace's own chain, which its
    // takeout carries: the version, never the words.
    crate::note_in_the_chain_by_the_machine(
        &handle,
        key.as_str(),
        "workspace.signed_up",
        serde_json::json!({ "terms": pending.asked.terms, "kind": pending.kind }),
    )
    .await?;
    // The code proved the address, as a provider's word does (spec 074).
    let session = match identity::sign_in_vouched_for(&handle, &owner).await? {
        Opened::Session(grant) => grant.token,
        Opened::Waiting(_) => return Err(AppError::internal("sign_up.second_step")),
    };
    let host = api
        .served
        .address_of(&key)
        .ok_or_else(|| AppError::internal("sign_up.no_address"))?;
    let state = tenant::get(&api.db, key.as_str()).await?.state;
    tracing::info!(
        tenant = key.as_str(),
        state,
        "a workspace was signed up for"
    );
    Ok(Made { host, session })
}

/// The codes sent, in a test: the one place a code is seen outside its mail.
#[cfg(test)]
pub(crate) static SENT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Send a code where the person asked, in every language the product speaks.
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
            xlarge_platform::i18n::in_every_language("sign_up.code.subject", &[])
                .replace("\n\n---\n\n", " / "),
            xlarge_platform::i18n::in_every_language("sign_up.code.body", &params),
        );
        return;
    }
    crate::demo::deliver_nowhere_as("sign-up", code);
}

/// The edge's question before it takes a certificate for a name (spec 084,
/// spec 179): a 200 only for the address of a workspace this server serves,
/// or for a custom domain that has been proved and whose workspace still
/// serves requests. Anything else is a 404, and a flood of custom names is
/// a 429, with nothing to read in any of them. No key: what it says is what
/// the name's certificate would say anyway. A name under this server's own
/// domain is not counted. A custom name is, at the door's costly cap, so
/// one edge asking for every new workspace is not what runs out.
pub async fn edge_ask(
    State(api): State<Api>,
    axum::extract::Query(asked): axum::extract::Query<HashMap<String, String>>,
) -> axum::http::StatusCode {
    use axum::http::StatusCode;
    let Served::ByHost { domain } = &api.served else {
        return StatusCode::NOT_FOUND;
    };
    let Some(name) = asked.get("domain") else {
        return StatusCode::NOT_FOUND;
    };
    let name = name.trim().trim_end_matches('.').to_ascii_lowercase();
    if let Some(label) = name
        .strip_suffix(domain.as_str())
        .and_then(|rest| rest.strip_suffix('.'))
        .filter(|label| !label.is_empty() && !label.contains('.') && !label.contains('_'))
    {
        let Ok(key) = TenantId::parse(label.replace('-', "_")) else {
            return StatusCode::NOT_FOUND;
        };
        return match tenant::get(&api.db, key.as_str()).await {
            Ok(record) if record.state().is_ok_and(|state| state.serves_requests()) => {
                StatusCode::OK
            }
            _ => StatusCode::NOT_FOUND,
        };
    }
    if !custom_ask_allowed(unix_secs()) {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    let Some(key) = xlarge_platform::site_host::workspace_of(&api.db, &name).await else {
        return StatusCode::NOT_FOUND;
    };
    match tenant::get(&api.db, key.as_str()).await {
        Ok(record) if record.state().is_ok_and(|state| state.serves_requests()) => StatusCode::OK,
        _ => StatusCode::NOT_FOUND,
    }
}

/// Custom-domain certificate asks in the current minute. The edge is one
/// caller, so the count is the server's, not one address's.
struct CustomAsks {
    minute: i64,
    count: u32,
}

static CUSTOM_ASKS: Mutex<CustomAsks> = Mutex::new(CustomAsks {
    minute: i64::MIN,
    count: 0,
});

/// A test sets a tight cap. Zero means the door's costly number.
static CUSTOM_ASK_CAP: AtomicU32 = AtomicU32::new(0);

fn custom_ask_cap() -> u32 {
    let set = CUSTOM_ASK_CAP.load(Ordering::Relaxed);
    if set > 0 {
        set
    } else {
        xlarge_door::Limits::default().costly_per_minute
    }
}

fn unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(0))
        .unwrap_or(0)
}

/// Whether this custom-domain ask is still inside the minute's cap.
fn custom_ask_allowed(now: i64) -> bool {
    let mut window = CUSTOM_ASKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let minute = now.div_euclid(60);
    if window.minute != minute {
        window.minute = minute;
        window.count = 0;
    }
    if window.count >= custom_ask_cap() {
        return false;
    }
    window.count = window.count.saturating_add(1);
    true
}

/// A test of the cap starts from an empty minute and a number it can reach.
#[cfg(test)]
pub(crate) fn tighten_custom_asks(cap: u32) {
    CUSTOM_ASK_CAP.store(cap, Ordering::Relaxed);
    let mut window = CUSTOM_ASKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    window.minute = i64::MIN;
    window.count = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_mail_address_is_known_by_its_domain_or_one_it_is_under() {
        for domain in [
            "gmail.com",
            "GMAIL.com",
            "yandex.com.tr",
            "mail.yandex.com.tr",
            "hotmail.com.tr",
        ] {
            assert!(free_mail(domain), "{domain}");
        }
        for domain in [
            "acme.com.tr",
            "yerly.tech",
            "mail.acme.com",
            "com.tr",
            "com",
        ] {
            assert!(!free_mail(domain), "{domain}");
        }
    }

    #[test]
    fn vkn_checks_the_last_digit_and_preserves_leading_zeroes() {
        assert_eq!(tax_number("tr", "001 000-0009").unwrap(), "0010000009");
        assert!(tax_number("tr", "0010000008").is_err());
        assert!(tax_number("tr", "").is_err());
    }

    #[test]
    fn tckn_checks_both_digits_and_the_first_digit() {
        assert_eq!(tax_number("tr", "10000000146").unwrap(), "10000000146");
        for invalid in ["10000000156", "10000000147", "00000000000"] {
            assert!(tax_number("tr", invalid).is_err());
        }
    }

    #[test]
    fn foreign_numbers_keep_their_spelling() {
        assert_eq!(tax_number("de", "  De-12 34 ").unwrap(), "De-12 34");
        assert!(tax_number("other", " 123 ").is_err());
        assert!(tax_number("other", "123456789012345678901").is_err());
    }

    #[test]
    fn a_workspace_name_is_a_host_name_s_label_and_not_the_service_s_own() {
        assert_eq!(
            workspace_key("Acme-Lab").expect("a name").as_str(),
            "acme_lab"
        );
        assert_eq!(workspace_key("lab42").expect("a name").as_str(), "lab42");
        for bad in [
            "ab",
            "4lab",
            "acme-",
            "ac--me",
            "acme_lab",
            "acme.lab",
            "acmé",
            &"a".repeat(31),
        ] {
            assert_eq!(
                workspace_key(bad).expect_err(bad).code,
                "sign_up.bad_name",
                "{bad}"
            );
        }
        for taken in ["www", "demo", "demo-3", "konsol"] {
            assert_eq!(
                workspace_key(taken).expect_err(taken).code,
                "sign_up.name_taken",
                "{taken}"
            );
        }
    }

    /// Sign-up stays closed until the operator sets the terms. The front page
    /// asks with GET, and a missing route is what the browser logs as an error.
    #[tokio::test]
    async fn a_closed_sign_up_answers_closed_and_still_refuses_to_make_one() {
        let app = crate::http::router(
            crate::http::Api {
                db: xlarge_platform::db::Db::nowhere(),
                files: xlarge_platform::files::Store::in_memory(),
                registry: crate::modules::registry().expect("a registry"),
                served: crate::workspaces::Served::One(
                    xlarge_platform::db::TenantId::parse("acme").expect("a key"),
                ),
                turns: crate::workspaces::Turns::default(),
                demo: None,
                sign_up: None,
                client_header: None,
                legal: None,
                site_domain: None,
            },
            None,
        );
        let response = tower::ServiceExt::oneshot(
            app.clone(),
            axum::http::Request::builder()
                .method("GET")
                .uri("/api/v1/sign-up")
                .body(axum::body::Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .expect("a body");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(body, serde_json::json!({ "closed": true }));

        let response = tower::ServiceExt::oneshot(
            app,
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/v1/sign-up")
                .header("content-type", "application/json")
                .body(axum::body::Body::from("{}"))
                .expect("a request"),
        )
        .await
        .expect("a response");
        assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
    }
}
