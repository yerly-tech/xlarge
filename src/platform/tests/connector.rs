//! A workspace as a connector (spec 036, ADR 0035), at the platform: what is
//! spent once stays spent once when many bring it at the same moment.
//!
//! The whole of it — a program registering, a person agreeing, the tokens and
//! MCP — is walked through the server in `src/apps/server/src/connector_walks.rs`.
//! What is here is the race, on whichever database it is given: the in-memory
//! engine in every test run, and the store a server keeps on disk in
//! `just rehearse connector`, because the two draw collisions apart
//! differently and the store on disk is the one that matters.

use xlarge_platform::connector::{self, Asked};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::lending;
use xlarge_platform::manifest::LendsDecl;
use xlarge_platform::registry::{ActionDef, ActionKind, Registry};

const CLAUDE: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "a-verifier-long-enough-to-be-one-of-forty-three-characters";
const AT_ONCE: usize = 8;

/// A module of this test's own with one read, and a set that lends it.
fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(lending::definitions())?;
    registry.add(connector::definitions())?;
    registry.add([ActionDef {
        name: "book.find",
        permission: "book.read",
        kind: ActionKind::Read,
        confirm: false,
        script_safe: true,
        summary: "The book",
        personal: &[],
        handler: |_, _| Box::pin(async { Ok(serde_json::json!({ "rows": [] })) }),
    }])?;
    registry.lendable(
        "book",
        &[],
        &[LendsDecl {
            name: "book.reading".into(),
            summary: "Read the book".into(),
            actions: vec!["book.find".into()],
            rate: 600,
            days: 30,
        }],
    )?;
    Ok(registry)
}

/// A person, signed in, in a workspace open to connectors.
async fn a_person(db: &Db, key: &str) -> Result<(Handle, Ctx, Registry)> {
    connector::configure(connector::Server {
        open: true,
        domain: None,
        port: 0,
        hosted: false,
    });
    // A workspace, made once: a rehearsal's database outlives a run.
    let made = xlarge_platform::tenant::create(
        db,
        xlarge_platform::tenant::NewTenant {
            key: key.into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await;
    if let Err(err) = made
        && err.code != "tenant.exists"
    {
        return Err(err);
    }
    let _ = xlarge_platform::entitlement::grant(db, key, "book", None, None).await;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    let email = format!("{}@example.com", xlarge_platform::new_id().to_lowercase());
    identity::create_user(
        &handle,
        NewUser {
            email: email.clone(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, &email, "a long enough password").await?;
    let ctx = Ctx::open(db, &Store::in_memory(), key, &grant.token).await?;
    let registry = registry()?;
    let shown = registry
        .call(&ctx, "agents.connector", serde_json::json!({}))
        .await?;
    if shown["setting"]["open"] != true {
        registry
            .call(
                &ctx,
                "agents.set_connector",
                serde_json::json!({ "open": true, "version": shown["setting"]["version"] }),
            )
            .await?;
    }
    Ok((handle, ctx, registry))
}

/// A program's code, as the browser brings it back.
async fn a_code(handle: &Handle, ctx: &Ctx, registry: &Registry) -> Result<(String, String)> {
    let client = connector::register(handle, "Claude", &[CLAUDE.to_string()]).await?;
    let request = connector::ask(
        handle,
        &Asked {
            client: client.id.clone(),
            redirect_uri: CLAUDE.into(),
            state: None,
            challenge: connector::challenge_of(VERIFIER),
            issuer: "https://acme.lab.example".into(),
            scopes: vec![connector::READ_SCOPE.into()],
        },
    )
    .await?;
    let agreed = registry
        .call(
            ctx,
            "agents.connect",
            serde_json::json!({ "id": request, "rights": "book.reading" }),
        )
        .await?;
    let link = agreed["secretLink"].as_str().unwrap_or_default();
    let code = link
        .split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("code="))
        .unwrap_or_default()
        .to_string();
    Ok((client.id, code))
}

/// Eight bring the same code, then the same refresh token, at once: one is
/// given tokens each time, and every other is told the grant is not valid —
/// never a collision of the store's.
async fn spent_once(db: &Db, key: &str, rounds: usize) -> Result<()> {
    let (handle, ctx, registry) = a_person(db, key).await?;
    for round in 0..rounds {
        let (client, code) = a_code(&handle, &ctx, &registry).await?;
        let tries: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                let handle = handle.clone();
                let (client, code) = (client.clone(), code.clone());
                tokio::spawn(async move {
                    connector::exchange(&handle, &code, &client, CLAUDE, VERIFIER).await
                })
            })
            .collect();
        let mut tokens = Vec::new();
        for one in tries {
            match one.await.expect("a try") {
                Ok(given) => tokens.push(given),
                Err(err) => assert_eq!(err.code, "oauth.invalid_grant", "round {round}"),
            }
        }
        assert_eq!(tokens.len(), 1, "round {round}: a code, once");

        let refresh = tokens[0].refresh_token.clone();
        let tries: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                let handle = handle.clone();
                let (client, refresh) = (client.clone(), refresh.clone());
                tokio::spawn(async move { connector::refresh(&handle, &refresh, &client).await })
            })
            .collect();
        let mut given = 0;
        for one in tries {
            match one.await.expect("a try") {
                Ok(_) => given += 1,
                Err(err) => assert_eq!(err.code, "oauth.invalid_grant", "round {round}"),
            }
        }
        assert_eq!(given, 1, "round {round}: a refresh token, once");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_code_and_a_refresh_token_are_each_spent_once() -> Result<()> {
    spent_once(&Db::in_memory().await?, "acme", 3).await
}

/// The refresh row is refused after the code is spent. The code has to come
/// back, or the program can never try the same exchange again.
#[tokio::test]
async fn a_code_is_given_back_when_the_token_cannot_be_issued() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, ctx, registry) = a_person(&db, "acme").await?;
    let (client, code) = a_code(&handle, &ctx, &registry).await?;
    refuse_a_new_refresh(&handle).await?;

    let refused = connector::exchange(&handle, &code, &client, CLAUDE, VERIFIER)
        .await
        .expect_err("the refresh row is refused");
    assert!(!refused.code.is_empty(), "{refused:?}");

    allow_a_new_refresh(&handle).await?;
    let tokens = connector::exchange(&handle, &code, &client, CLAUDE, VERIFIER).await?;
    assert!(!tokens.access_token.is_empty());
    assert!(!tokens.refresh_token.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_sweep_keeps_a_refresh_token_that_has_not_been_spent() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, ctx, registry) = a_person(&db, "acme").await?;
    let (client, code) = a_code(&handle, &ctx, &registry).await?;
    let tokens = connector::exchange(&handle, &code, &client, CLAUDE, VERIFIER).await?;

    xlarge_platform::door::sweep(&handle, chrono::Utc::now()).await?;
    let next = connector::refresh(&handle, &tokens.refresh_token, &client).await?;
    assert!(!next.access_token.is_empty());
    Ok(())
}

/// The same for a refresh token: spending it and then failing to write the
/// next one must leave the token usable.
#[tokio::test]
async fn a_refresh_token_is_given_back_when_the_next_one_cannot_be_issued() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, ctx, registry) = a_person(&db, "acme").await?;
    let (client, code) = a_code(&handle, &ctx, &registry).await?;
    let tokens = connector::exchange(&handle, &code, &client, CLAUDE, VERIFIER).await?;
    refuse_a_new_refresh(&handle).await?;

    let refresh = tokens.refresh_token.clone();
    let refused = connector::refresh(&handle, &refresh, &client)
        .await
        .expect_err("the next refresh row is refused");
    assert!(!refused.code.is_empty(), "{refused:?}");

    allow_a_new_refresh(&handle).await?;
    let again = connector::refresh(&handle, &refresh, &client).await?;
    assert!(!again.access_token.is_empty());
    assert!(!again.refresh_token.is_empty());
    Ok(())
}

async fn refuse_a_new_refresh(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE refresh_refused ON TABLE oauth_refresh
             WHEN $event = \"CREATE\" THEN { THROW 'refused' };",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(())
}

async fn allow_a_new_refresh(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query("REMOVE EVENT refresh_refused ON TABLE oauth_refresh;")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(())
}

/// The same, on the store a server keeps on disk. `just rehearse connector`
/// starts the database and names it in `XLARGE_REHEARSAL_DB`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a rehearsal: just rehearse connector"]
async fn spent_once_on_a_real_database() -> Result<()> {
    let endpoint = std::env::var("XLARGE_REHEARSAL_DB").expect("XLARGE_REHEARSAL_DB");
    let db = Db::connect_as(
        &endpoint,
        "rehearsal",
        Some(xlarge_platform::db::Credentials {
            username: std::env::var("XLARGE_DB_USER").expect("XLARGE_DB_USER"),
            password: std::env::var("XLARGE_DB_PASS").expect("XLARGE_DB_PASS"),
            level: xlarge_platform::db::Level::Root,
        }),
    )
    .await?;
    spent_once(&db, "connector_race", 10).await?;
    println!("ten rounds of {AT_ONCE} at once: each code and each refresh token spent once");
    Ok(())
}
