//! Single sign-on for a workspace (spec 074), against a fake provider on this
//! machine with keys of its own: a person signs in and is bound to the
//! provider's subject; every check refuses with the same answer; a rotated key
//! is fetched again once and the keys outlive an outage for a while; one
//! workspace's sign-in opens that workspace alone; nothing is asked of an
//! address inside; and the client secret is sealed and nowhere else.

use std::sync::{Arc, LazyLock, Mutex};

use chrono::{DateTime, Duration, Utc};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::{self, Answer, Egress};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Opened, Role, UserState};
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::sso::{
    self,
    fake::{Fake, Person, Returned, Twist},
};
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";
const CLIENT: &str = "xl-client";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

/// The client secret these tests connect with, drawn for each run and
/// findable wherever it leaks.
static SECRET: LazyLock<String> =
    LazyLock::new(|| format!("cs-{}", xlarge_platform::ids::new_id()));

/// Every fake provider this process has, each on a host of its own so that
/// no test reads another's keys.
static PROVIDERS: LazyLock<Mutex<Vec<Arc<Fake>>>> = LazyLock::new(Default::default);

/// This process's server: it keeps secrets, a workspace is reached at
/// `https://<key>.lab.example`, and the network is the fake providers. A name
/// starting `inside.` resolves inside, as a name an attacker owns can.
fn serve() {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    sso::serve(sso::Served {
        returns_to: |tenant| Some(format!("https://{}.lab.example", tenant.as_str())),
    });
    egress::stand_in_for_this_process(Egress::stand_in(
        Arc::new(|host| {
            Box::pin(async move {
                let ip = if host.starts_with("inside.") {
                    "10.0.0.5"
                } else {
                    "93.184.216.34"
                };
                Ok(vec![ip.parse().expect("an address")])
            })
        }),
        Arc::new(|outgoing| {
            Box::pin(async move {
                let providers = PROVIDERS.lock().expect("the providers").clone();
                Ok(providers
                    .iter()
                    .find_map(|provider| provider.answer(&outgoing))
                    .unwrap_or(Answer {
                        status: 404,
                        body: Vec::new(),
                    }))
            })
        }),
    ));
}

fn provider(host: &str) -> Arc<Fake> {
    let fake = Fake::new(host, CLIENT, &SECRET);
    PROVIDERS.lock().expect("the providers").push(fake.clone());
    fake
}

struct Ready {
    db: Db,
    handle: Handle,
    tenant: TenantId,
    owner: Ctx,
    manager: Ctx,
    registry: Registry,
}

/// A workspace with an owner, a manager and Ayse on the staff, all at
/// acme.com.
async fn workspace(db: &Db, key: &str) -> Result<Ready> {
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let tenant = TenantId::parse(key)?;
    let handle = db.tenant(&tenant).await?;
    identity::migrate(&handle).await?;
    let files = Store::in_memory();
    let mut sessions = Vec::new();
    for (email, role) in [
        ("owner@acme.com", Role::Owner),
        ("manager@acme.com", Role::Manager),
        ("ayse@acme.com", Role::Staff),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some(PASSWORD.into()),
            },
        )
        .await?;
        let grant = identity::sign_in(&handle, email, PASSWORD).await?;
        sessions.push(Ctx::open(db, &files, key, &grant.token).await?);
    }
    let mut registry = Registry::new();
    registry.add(sso::definitions())?;
    let manager = sessions.swap_remove(1);
    let owner = sessions.swap_remove(0);
    Ok(Ready {
        db: db.clone(),
        handle,
        tenant,
        owner,
        manager,
        registry,
    })
}

async fn ready() -> Result<Ready> {
    serve();
    workspace(&Db::in_memory().await?, "acme").await
}

impl Ready {
    async fn connect(&self, fake: &Fake) -> Result<serde_json::Value> {
        self.registry
            .call(
                &self.owner,
                "identity.connect_single_sign_on",
                serde_json::json!({
                    "issuer": fake.issuer(),
                    "clientId": CLIENT,
                    "clientSecret": &*SECRET,
                    "name": "Acme",
                    "domains": "acme.com",
                }),
            )
            .await
    }

    /// Leave for the provider, sign in there as `person`, and come back.
    async fn through(
        &self,
        fake: &Fake,
        person: Person,
        twist: Twist,
        now: DateTime<Utc>,
    ) -> std::result::Result<Opened, sso::Refused> {
        let started = sso::start(&self.handle, &self.tenant, now).await?;
        let back = fake.authorize_at(&started.url, person, twist, Some(now));
        sso::sign_in(&self.handle, &self.tenant, came_back(&started, &back), now).await
    }
}

/// What a tab brings back: the flow it kept, and the provider's answer.
fn came_back<'a>(started: &'a sso::Started, back: &'a Returned) -> sso::Back<'a> {
    sso::Back {
        flow: &started.flow,
        state: &back.state,
        code: &back.code,
    }
}

fn ayse() -> Person {
    Person::new("ayse@acme.com", "subject-ayse")
}

fn session(opened: Opened) -> identity::Grant {
    match opened {
        Opened::Session(grant) => grant,
        Opened::Waiting(_) => panic!("a session, not a sign-in that waits"),
    }
}

/// The owner connects a provider; a person leaves for it, comes back and has
/// a session; the request carried PKCE, a `state` and a `nonce`, and named
/// the workspace's own address to come back to; the account is bound to the
/// provider's subject, which opens it even after the provider gives it
/// another address.
#[tokio::test]
async fn a_person_signs_in_with_the_provider() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-signs-in.example");
    let shown = ready.connect(&fake).await?;
    assert_eq!(shown["provider"]["name"], "Acme");
    assert_eq!(shown["provider"]["domains"], "acme.com");
    assert_eq!(
        shown["provider"]["tokenEndpoint"],
        format!("{}/token", fake.issuer())
    );
    assert_eq!(shown["secretSet"], true);
    assert_eq!(shown["returnAddress"], "https://acme.lab.example/sso");
    assert_eq!(
        sso::offered(&ready.handle, &ready.tenant).await?.as_deref(),
        Some("Acme")
    );

    let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    let asked: std::collections::HashMap<String, String> = reqwest::Url::parse(&url)
        .expect("an address")
        .query_pairs()
        .into_owned()
        .collect();
    assert!(
        url.starts_with(&format!("{}/authorize?", fake.issuer())),
        "{url}"
    );
    assert_eq!(asked["response_type"], "code");
    assert_eq!(asked["client_id"], CLIENT);
    assert_eq!(asked["redirect_uri"], "https://acme.lab.example/sso");
    assert_eq!(asked["code_challenge_method"], "S256");
    assert_eq!(asked["scope"], "openid email profile");
    for named in ["state", "nonce", "code_challenge"] {
        assert!(asked[named].len() >= 43, "{named}: {}", asked[named]);
    }

    let back = fake.authorize(&url, ayse(), Twist::None);
    let grant = session(
        sso::sign_in(
            &ready.handle,
            &ready.tenant,
            came_back(&started, &back),
            Utc::now(),
        )
        .await
        .map_err(AppError::from)?,
    );
    assert_eq!(grant.user.email, "ayse@acme.com");
    let principal = identity::authenticate(&ready.handle, &grant.token).await?;
    assert_eq!(principal.user, grant.user.id);

    // Renamed at the provider: the subject still opens Ayse's account.
    let renamed = Person::new("ayse.yilmaz@acme.com", "subject-ayse");
    let again = session(
        ready
            .through(&fake, renamed, Twist::None, Utc::now())
            .await
            .map_err(AppError::from)?,
    );
    assert_eq!(again.user.id, grant.user.id);
    Ok(())
}

/// A token shaped as Microsoft Entra ID's, which says an address is verified
/// with `xms_edov` and sends no `email_verified`: let in when its domain is
/// verified, refused when it is not.
#[tokio::test]
async fn an_entra_shaped_token_says_verified_its_own_way() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-entra.example");
    ready.connect(&fake).await?;
    session(
        ready
            .through(
                &fake,
                ayse(),
                Twist::Entra {
                    domain_verified: true,
                },
                Utc::now(),
            )
            .await
            .map_err(AppError::from)?,
    );
    let refused = ready
        .through(
            &fake,
            ayse(),
            Twist::Entra {
                domain_verified: false,
            },
            Utc::now(),
        )
        .await
        .expect_err("a domain nobody verified");
    assert_eq!(refused.check(), "email_not_verified");
    Ok(())
}

/// The same provider signing with RS256.
#[tokio::test]
async fn a_provider_that_signs_with_rsa() -> Result<()> {
    let ready = ready().await?;
    let fake = Fake::with_rsa("idp-rsa.example", CLIENT, &SECRET);
    PROVIDERS.lock().expect("the providers").push(fake.clone());
    ready.connect(&fake).await?;
    let grant = session(
        ready
            .through(&fake, ayse(), Twist::None, Utc::now())
            .await
            .map_err(AppError::from)?,
    );
    assert_eq!(grant.user.email, "ayse@acme.com");
    // A token signed by another RSA key under the published key's id.
    let refused = ready
        .through(&fake, ayse(), Twist::OtherKey, Utc::now())
        .await
        .expect_err("another key");
    assert_eq!(refused.check(), "signature");
    Ok(())
}

/// Every way a sign-in is refused, each answered to the person in the same
/// words, the check named only for the log and the chain.
#[tokio::test]
async fn every_check_refuses_with_the_same_answer() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-refuses.example");
    ready.connect(&fake).await?;
    let now = Utc::now();

    let cases: Vec<(Twist, Person, &str)> = vec![
        (Twist::OtherKey, ayse(), "signature"),
        (Twist::AlgNone, ayse(), "header"),
        (Twist::Hs256, ayse(), "algorithm"),
        (Twist::Audience("another-client".into()), ayse(), "audience"),
        (
            Twist::Issuer("https://elsewhere.example".into()),
            ayse(),
            "issuer",
        ),
        (Twist::Expired, ayse(), "expired"),
        (Twist::IssuedLater, ayse(), "issued_later"),
        (Twist::Nonce("another-sign-in".into()), ayse(), "nonce"),
        (Twist::UnknownKey, ayse(), "unknown_key"),
        (
            Twist::None,
            Person {
                verified: false,
                ..ayse()
            },
            "email_not_verified",
        ),
        (
            Twist::None,
            Person::new("ayse@elsewhere.com", "subject-elsewhere"),
            "domain",
        ),
        (
            Twist::None,
            Person::new("nobody@acme.com", "subject-nobody"),
            "no_account",
        ),
    ];
    for (twist, person, check) in cases {
        let refused = ready
            .through(&fake, person, twist.clone(), now)
            .await
            .expect_err(check);
        assert_eq!(refused.check(), check, "{twist:?}");
        assert_eq!(
            AppError::from(refused).code,
            "auth.single_sign_on_refused",
            "{twist:?}"
        );
    }

    // A closed account.
    identity::set_state(&ready.handle, "manager@acme.com", UserState::Disabled).await?;
    let refused = ready
        .through(
            &fake,
            Person::new("manager@acme.com", "subject-manager"),
            Twist::None,
            now,
        )
        .await
        .expect_err("closed");
    assert_eq!(refused.check(), "closed");

    // A `state` spent once, and one older than ten minutes.
    let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    let back = fake.authorize(&url, ayse(), Twist::None);
    sso::sign_in(
        &ready.handle,
        &ready.tenant,
        came_back(&started, &back),
        now,
    )
    .await
    .map_err(AppError::from)?;
    let twice = sso::sign_in(
        &ready.handle,
        &ready.tenant,
        came_back(&started, &back),
        now,
    )
    .await
    .expect_err("spent");
    assert_eq!(twice.check(), "state");

    let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    let back = fake.authorize(&url, ayse(), Twist::None);
    let eleven_minutes_on = Utc::now() + Duration::minutes(11);
    let late = sso::sign_in(
        &ready.handle,
        &ready.tenant,
        came_back(&started, &back),
        eleven_minutes_on,
    )
    .await
    .expect_err("late");
    assert_eq!(late.check(), "flow_expired");

    // A code the provider never gave.
    let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    let back = fake.authorize(&url, ayse(), Twist::None);
    let made_up = Returned {
        code: "a-made-up-code".into(),
        ..back
    };
    let wrong = sso::sign_in(
        &ready.handle,
        &ready.tenant,
        came_back(&started, &made_up),
        now,
    )
    .await
    .expect_err("not the provider's code");
    assert_eq!(wrong.check(), "exchange");
    Ok(())
}

/// A link carrying somebody else's code and `state` — a sign-in an attacker
/// started in their own browser — signs nobody in as them: only the tab that
/// started a sign-in holds its flow (a login CSRF, found by this spec's
/// security review). Nor does a flow that was tampered with.
#[tokio::test]
async fn only_the_tab_that_left_can_come_back() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-csrf.example");
    ready.connect(&fake).await?;
    // The attacker's sign-in, as themselves.
    let theirs = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let their_back = fake.authorize(
        &theirs.url,
        Person::new("manager@acme.com", "subject-manager"),
        Twist::None,
    );
    // The victim's tab, with a sign-in of its own under way, or none.
    let mine = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    for flow in [mine.flow.as_str(), ""] {
        let refused = sso::sign_in(
            &ready.handle,
            &ready.tenant,
            sso::Back {
                flow,
                state: &their_back.state,
                code: &their_back.code,
            },
            Utc::now(),
        )
        .await
        .expect_err("somebody else's code");
        assert!(
            ["flow", "shape"].contains(&refused.check()),
            "{}",
            refused.check()
        );
    }
    // A flow with one character changed opens nothing.
    let mut tampered = theirs.flow.clone().into_bytes();
    let at = tampered.len() / 2;
    tampered[at] = if tampered[at] == b'A' { b'B' } else { b'A' };
    let tampered = String::from_utf8(tampered).expect("text");
    let refused = sso::sign_in(
        &ready.handle,
        &ready.tenant,
        sso::Back {
            flow: &tampered,
            state: &their_back.state,
            code: &their_back.code,
        },
        Utc::now(),
    )
    .await
    .expect_err("tampered");
    assert_eq!(refused.check(), "flow");
    // And the attacker's own tab still finishes theirs: nothing was spent.
    session(
        sso::sign_in(
            &ready.handle,
            &ready.tenant,
            came_back(&theirs, &their_back),
            Utc::now(),
        )
        .await
        .map_err(AppError::from)?,
    );
    Ok(())
}

/// An address that moved to somebody else at the provider does not take the
/// account its first subject holds (the company's condition 2).
#[tokio::test]
async fn an_address_that_moved_does_not_take_the_account() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-moved.example");
    ready.connect(&fake).await?;
    session(
        ready
            .through(&fake, ayse(), Twist::None, Utc::now())
            .await
            .map_err(AppError::from)?,
    );
    let somebody_else = Person::new("ayse@acme.com", "subject-of-somebody-else");
    let refused = ready
        .through(&fake, somebody_else, Twist::None, Utc::now())
        .await
        .expect_err("bound to another subject");
    assert_eq!(refused.check(), "bound_to_another");
    Ok(())
}

/// A key the provider rotated is fetched again, once; an unknown key just
/// after is refused without asking again (condition 4).
#[tokio::test]
async fn a_rotated_key_is_fetched_again_once() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-rotates.example");
    ready.connect(&fake).await?;
    let t0 = Utc::now();
    session(
        ready
            .through(&fake, ayse(), Twist::None, t0)
            .await
            .map_err(AppError::from)?,
    );
    assert_eq!(fake.key_fetches(), 1);

    fake.rotate();
    let later = t0 + Duration::minutes(2);
    session(
        ready
            .through(&fake, ayse(), Twist::None, later)
            .await
            .map_err(AppError::from)?,
    );
    assert_eq!(fake.key_fetches(), 2, "the new key, fetched once");

    let unknown = ready
        .through(
            &fake,
            ayse(),
            Twist::UnknownKey,
            later + Duration::seconds(10),
        )
        .await
        .expect_err("a key nobody published");
    assert_eq!(unknown.check(), "unknown_key");
    assert_eq!(fake.key_fetches(), 2, "not asked again within a minute");
    Ok(())
}

/// When the provider stops serving its keys, the ones fetched still sign
/// people in for a day; after that nothing is signed in with them, and the
/// provider is asked again at the pace of one call a minute (condition 4).
#[tokio::test]
async fn the_keys_outlive_an_outage_for_a_while() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-outage.example");
    ready.connect(&fake).await?;
    let t0 = Utc::now();
    session(
        ready
            .through(&fake, ayse(), Twist::None, t0)
            .await
            .map_err(AppError::from)?,
    );
    fake.keys_go_down(true);

    // Two hours on: the keys are old, the provider does not answer, and the
    // ones kept still open the sign-in.
    let two_hours = t0 + Duration::hours(2);
    session(
        ready
            .through(&fake, ayse(), Twist::None, two_hours)
            .await
            .map_err(AppError::from)?,
    );
    assert_eq!(fake.key_fetches(), 2, "asked, and not answered");

    // A day and an hour on: refused.
    let next_day = t0 + Duration::hours(25);
    let refused = ready
        .through(&fake, ayse(), Twist::None, next_day)
        .await
        .expect_err("keys too old");
    assert_eq!(refused.check(), "keys_too_old");
    assert_eq!(fake.key_fetches(), 3);

    // Back up: not asked within the minute, then asked and answered.
    fake.keys_go_down(false);
    let refused = ready
        .through(&fake, ayse(), Twist::None, next_day + Duration::seconds(30))
        .await
        .expect_err("not asked yet");
    assert_eq!(refused.check(), "keys_too_old");
    assert_eq!(fake.key_fetches(), 3);
    session(
        ready
            .through(&fake, ayse(), Twist::None, next_day + Duration::minutes(2))
            .await
            .map_err(AppError::from)?,
    );
    assert_eq!(fake.key_fetches(), 4);
    Ok(())
}

/// The same address in two workspaces: a sign-in that left from one opens
/// that one, and its `state` and its session mean nothing in the other
/// (condition 3).
#[tokio::test]
async fn one_workspace_s_sign_in_opens_that_workspace_alone() -> Result<()> {
    let acme = ready().await?;
    let beta = workspace(&acme.db, "beta").await?;
    let fake = provider("idp-two-workspaces.example");
    acme.connect(&fake).await?;
    beta.connect(&fake).await?;

    let started = sso::start(&acme.handle, &acme.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    assert!(url.contains("acme.lab.example"), "{url}");
    let back = fake.authorize(&url, ayse(), Twist::None);
    let elsewhere = sso::sign_in(
        &beta.handle,
        &beta.tenant,
        came_back(&started, &back),
        Utc::now(),
    )
    .await
    .expect_err("a sign-in of acme's at beta");
    assert_eq!(elsewhere.check(), "flow");

    let started = sso::start(&acme.handle, &acme.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    let back = fake.authorize(&url, ayse(), Twist::None);
    let grant = session(
        sso::sign_in(
            &acme.handle,
            &acme.tenant,
            came_back(&started, &back),
            Utc::now(),
        )
        .await
        .map_err(AppError::from)?,
    );
    assert!(
        identity::authenticate(&acme.handle, &grant.token)
            .await
            .is_ok()
    );
    assert!(
        identity::authenticate(&beta.handle, &grant.token)
            .await
            .is_err(),
        "acme's session opens nothing at beta"
    );
    // Beta's own Ayse is not bound by acme's sign-in.
    let mut bound = beta
        .handle
        .conn()
        .query("SELECT VALUE id FROM sso_binding")
        .await
        .map_err(AppError::from)?;
    let bound: Vec<serde_json::Value> = bound.take(0).map_err(AppError::from)?;
    assert!(bound.is_empty(), "{bound:?}");
    Ok(())
}

/// An invited person finishes joining with single sign-on, without a code;
/// somebody asked for the second step waits for it.
#[tokio::test]
async fn an_invitation_is_finished_and_the_second_step_still_asked() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-joins.example");
    ready.connect(&fake).await?;
    let invited = identity::create_user(
        &ready.handle,
        NewUser {
            email: "new@acme.com".into(),
            name: "New".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    assert_eq!(invited.state, "invited");
    session(
        ready
            .through(
                &fake,
                Person::new("new@acme.com", "subject-new"),
                Twist::None,
                Utc::now(),
            )
            .await
            .map_err(AppError::from)?,
    );
    assert_eq!(
        identity::get_user(&ready.handle, "new@acme.com")
            .await?
            .state,
        "active"
    );

    // Ayse keeps an app: single sign-on is her first step, not both.
    let ayse_id = identity::get_user(&ready.handle, "ayse@acme.com").await?.id;
    ready
        .handle
        .conn()
        .query(
            "CREATE authenticator SET user = type::record('app_user', $user),
                 sealed = 'sealed', key_id = '0123456789abcdef', confirmed_at = time::now()",
        )
        .bind(("user", ayse_id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    match ready
        .through(&fake, ayse(), Twist::None, Utc::now())
        .await
        .map_err(AppError::from)?
    {
        Opened::Waiting(held) => assert_eq!(held.next, second_step::ENTER),
        Opened::Session(_) => panic!("Ayse is asked for her app's code"),
    }
    Ok(())
}

/// Nothing is asked of an address inside: an issuer that is one, or a name
/// that resolves to one, is refused when it is connected; a provider whose
/// configuration points the server inside is refused at the sign-in
/// (condition 1).
#[tokio::test]
async fn no_request_is_turned_inward() -> Result<()> {
    let ready = ready().await?;
    for (issuer, code) in [
        ("https://inside.example", "egress.address_refused"),
        ("https://10.0.0.1", "egress.address_refused"),
        ("https://169.254.169.254", "egress.address_refused"),
        ("https://[::1]", "egress.address_refused"),
        ("http://idp.example", "egress.https_only"),
        ("https://idp.example:8443", "egress.port_443_only"),
    ] {
        let refused = ready
            .registry
            .call(
                &ready.owner,
                "identity.connect_single_sign_on",
                serde_json::json!({
                    "issuer": issuer, "clientId": CLIENT, "clientSecret": &*SECRET,
                    "name": "Acme", "domains": "acme.com",
                }),
            )
            .await
            .expect_err(issuer);
        assert_eq!(refused.code, code, "{issuer}");
    }

    // A provider that, once connected, names a host inside for its token
    // endpoint and its keys.
    let fake = provider("idp-points-inside.example");
    fake.point_to("inside.idp-points-inside.example");
    ready.connect(&fake).await?;
    let refused = ready
        .through(&fake, ayse(), Twist::None, Utc::now())
        .await
        .expect_err("an exchange inside");
    assert_eq!(refused.check(), "exchange_unreachable");
    Ok(())
}

/// The owner alone connects one; a manager is refused. Taken away, nothing
/// is offered, no sign-in starts, and every binding goes with it.
#[tokio::test]
async fn the_owner_connects_and_disconnects() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-owner.example");
    let refused = ready
        .registry
        .call(
            &ready.manager,
            "identity.connect_single_sign_on",
            serde_json::json!({
                "issuer": fake.issuer(), "clientId": CLIENT, "clientSecret": &*SECRET,
                "name": "Acme", "domains": "acme.com",
            }),
        )
        .await
        .expect_err("the owner's");
    assert_eq!(refused.code, "action.not_allowed");

    let shown = ready.connect(&fake).await?;
    // Changed without the secret: the one kept stays.
    let version = shown["provider"]["version"].clone();
    let changed = ready
        .registry
        .call(
            &ready.owner,
            "identity.connect_single_sign_on",
            serde_json::json!({
                "issuer": fake.issuer(), "clientId": CLIENT, "name": "Acme people",
                "domains": "acme.com, acme.co.uk", "version": version,
            }),
        )
        .await?;
    assert_eq!(changed["provider"]["name"], "Acme people");
    assert_eq!(changed["provider"]["domains"], "acme.com, acme.co.uk");
    assert_eq!(changed["secretSet"], true);
    // A stale version is refused.
    let stale = ready
        .registry
        .call(
            &ready.owner,
            "identity.connect_single_sign_on",
            serde_json::json!({
                "issuer": fake.issuer(), "clientId": CLIENT, "name": "Acme",
                "domains": "acme.com", "version": version,
            }),
        )
        .await
        .expect_err("stale");
    assert_eq!(stale.code, "identity.sso_stale");

    session(
        ready
            .through(&fake, ayse(), Twist::None, Utc::now())
            .await
            .map_err(AppError::from)?,
    );
    let shown = ready
        .registry
        .call(
            &ready.owner,
            "identity.disconnect_single_sign_on",
            serde_json::json!({}),
        )
        .await?;
    assert!(shown["provider"].is_null(), "{shown}");
    assert_eq!(shown["secretSet"], false);
    assert!(sso::offered(&ready.handle, &ready.tenant).await?.is_none());
    let none = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .expect_err("no provider");
    assert_eq!(none.check(), "no_provider");
    let mut rows = ready
        .handle
        .conn()
        .query("SELECT VALUE id FROM sso_binding; SELECT VALUE id FROM sso_secret;")
        .await
        .map_err(AppError::from)?;
    for statement in 0..2 {
        let left: Vec<serde_json::Value> = rows.take(statement).map_err(AppError::from)?;
        assert!(left.is_empty(), "statement {statement}: {left:?}");
    }
    Ok(())
}

/// Eight people coming back with the same `state` at once: one session, and
/// seven refusals (the flow is spent in one statement on its own record), at
/// a provider that would take the code eight times.
/// Eight subjects claiming one account at once: one binding (its record's
/// key and the unique index on `user`).
#[tokio::test]
async fn eight_at_once_spend_one_state_and_bind_one_subject() -> Result<()> {
    let ready = ready().await?;
    let fake = provider("idp-eight.example");
    fake.takes_codes_twice();
    ready.connect(&fake).await?;

    let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    let back = fake.authorize(&url, ayse(), Twist::None);
    let tries = (0..8).map(|_| {
        sso::sign_in(
            &ready.handle,
            &ready.tenant,
            came_back(&started, &back),
            Utc::now(),
        )
    });
    let outcomes = futures::future::join_all(tries).await;
    assert_eq!(
        outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
        1,
        "{outcomes:?}"
    );

    // The manager's account, never bound, claimed by eight subjects at once.
    let mut trips = Vec::new();
    for at in 0..8 {
        let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
            .await
            .map_err(AppError::from)?;
        let back = fake.authorize(
            &started.url,
            Person::new("manager@acme.com", &format!("subject-{at}")),
            Twist::None,
        );
        trips.push((started, back));
    }
    let tries = trips.iter().map(|(started, back)| {
        sso::sign_in(
            &ready.handle,
            &ready.tenant,
            came_back(started, back),
            Utc::now(),
        )
    });
    let outcomes = futures::future::join_all(tries).await;
    assert_eq!(
        outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
        1,
        "{outcomes:?}"
    );
    // One person coming back from two tabs at once, on their first sign-in:
    // both are let in, and bound once.
    let mut tabs = Vec::new();
    for _ in 0..2 {
        let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
            .await
            .map_err(AppError::from)?;
        let back = fake.authorize(
            &started.url,
            Person::new("owner@acme.com", "subject-owner"),
            Twist::None,
        );
        tabs.push((started, back));
    }
    let both = futures::future::join_all(tabs.iter().map(|(started, back)| {
        sso::sign_in(
            &ready.handle,
            &ready.tenant,
            came_back(started, back),
            Utc::now(),
        )
    }))
    .await;
    assert!(both.iter().all(|one| one.is_ok()), "{both:?}");

    let mut bound = ready
        .handle
        .conn()
        .query("SELECT VALUE subject FROM sso_binding WHERE user = type::record('app_user', $user)")
        .bind((
            "user",
            identity::get_user(&ready.handle, "manager@acme.com")
                .await?
                .id,
        ))
        .await
        .map_err(AppError::from)?;
    let bound: Vec<String> = bound.take(0).map_err(AppError::from)?;
    assert_eq!(bound.len(), 1, "{bound:?}");
    Ok(())
}

/// The client secret is sealed at rest, and in no answer, row a person
/// reads, chain entry, takeout or log line; nor is any code or token of a
/// sign-in in the log. A secret sealed under another server's key is asked
/// for again, and nothing is offered meanwhile.
#[tokio::test]
async fn the_secret_is_sealed_and_nowhere_else() -> Result<()> {
    let ready = ready().await?;
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);

    let fake = provider("idp-secret.example");
    let shown = ready.connect(&fake).await?;
    let read = ready
        .registry
        .call(
            &ready.owner,
            "identity.single_sign_on",
            serde_json::json!({}),
        )
        .await?;
    for answer in [&shown, &read] {
        assert!(!answer.to_string().contains(&*SECRET), "{answer}");
    }

    let started = sso::start(&ready.handle, &ready.tenant, Utc::now())
        .await
        .map_err(AppError::from)?;
    let url = started.url.clone();
    let back = fake.authorize(&url, ayse(), Twist::None);
    session(
        sso::sign_in(
            &ready.handle,
            &ready.tenant,
            came_back(&started, &back),
            Utc::now(),
        )
        .await
        .map_err(AppError::from)?,
    );

    let mut rows = ready
        .handle
        .conn()
        .query(
            "SELECT * FROM sso_secret; SELECT * FROM sso_provider; SELECT * FROM audit;
             SELECT * FROM sso_spent;",
        )
        .await
        .map_err(AppError::from)?;
    for statement in 0..4 {
        let found: Vec<serde_json::Value> = rows.take(statement).map_err(AppError::from)?;
        let text = serde_json::to_string(&found).expect("text");
        assert!(!found.is_empty(), "statement {statement}");
        assert!(!text.contains(&*SECRET), "statement {statement}: {text}");
        assert!(!text.contains(&back.state), "statement {statement}: {text}");
    }

    let takeout = tenant::export(&ready.db, &Store::in_memory(), "acme").await?;
    assert!(!takeout.contains(&*SECRET));
    assert!(
        !takeout.contains("sso_secret:"),
        "no takeout carries the secret"
    );
    assert!(!takeout.contains("sso_spent:"), "nor a sign-in's state");
    assert!(
        takeout.contains("sso_provider:"),
        "the provider's settings travel"
    );

    let logs = log.text();
    assert!(!logs.is_empty(), "the test read the log");
    for kept_out in [
        SECRET.as_str(),
        &back.code,
        &back.state,
        &started.flow,
        "eyJ",
    ] {
        assert!(!logs.contains(kept_out), "{kept_out} in {logs}");
    }

    // Sealed under another server's key: a restore.
    ready
        .handle
        .conn()
        .query("UPDATE sso_secret SET key_id = 'another00servers'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let shown = ready
        .registry
        .call(
            &ready.owner,
            "identity.single_sign_on",
            serde_json::json!({}),
        )
        .await?;
    assert_eq!(shown["secretSet"], false);
    assert!(sso::offered(&ready.handle, &ready.tenant).await?.is_none());
    Ok(())
}
