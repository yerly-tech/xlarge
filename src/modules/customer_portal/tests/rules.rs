//! Every rule this module promises, with a test that tries to break it.
//!
//! The portal is the one door into a workspace that is not a person's, so the
//! tests go through the registry and a real portal session — the path a
//! customer's browser takes — rather than calling the functions directly.

use xlarge_module_customer_portal::actions;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::lookup;
use xlarge_platform::readings_sink::Answer;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

/// A laboratory with two customers, each with a sample booked in, and somebody
/// at the laboratory signed in.
struct World {
    db: Db,
    handle: Handle,
    staff: Ctx,
    ours: (String, String),
    theirs: (String, String),
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    // The portal shows a laboratory's samples and reports, which a
    // laboratory's build brings. The laboratory left the core (spec 207 step
    // 2.5), so the test stands in for it: a table of samples and the answers
    // the portal asks for by name (step 1.4).
    laboratory(&handle).await?;
    xlarge_module_customer_portal::migrate(&handle).await?;
    for module in ["partners", "lab_samples", "lab_reports", "customer_portal"] {
        entitlement::grant(&db, "acme", module, None, None).await?;
    }
    identity::create_user(
        &handle,
        NewUser {
            email: "clerk@example.com".into(),
            name: "A clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "clerk@example.com", "a long enough password").await?;
    let staff = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;

    let mut made = Vec::new();
    // turkish-on-purpose: two customers named the way a Turkish laboratory's
    // customers are, since the portal shows them their own name back.
    for name in ["Acme Kimya", "Globex Gıda"] {
        let partner = xlarge_module_partners::actions::create(
            &handle,
            serde_json::from_value(serde_json::json!({ "name": name })).expect("a partner"),
        )
        .await?;
        let sample: Option<String> = handle
            .conn()
            .query(
                "(CREATE sample SET partner = $partner, description = $description
                     RETURN VALUE record::id(id))[0]",
            )
            .bind(("partner", partner.id.clone()))
            .bind(("description", format!("{name}'s water")))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        made.push((partner.id, sample.expect("a sample")));
    }
    let theirs = made.pop().expect("theirs");
    let ours = made.pop().expect("ours");
    Ok(World {
        db,
        handle,
        staff,
        ours,
        theirs,
    })
}

/// A laboratory's samples and reports, as this test stands in for them: a
/// table of samples, each a customer's, and the three answers the portal asks
/// for by name. A sample's report is one line naming it.
async fn laboratory(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query("DEFINE TABLE OVERWRITE sample SCHEMALESS")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    lookup::answer("lab_samples.samples_of", samples_of);
    lookup::answer("lab_samples.partner_of", partner_of);
    lookup::answer("lab_reports.report", report);
    Ok(())
}

/// `{ partner }` → a listing of that customer's samples.
fn samples_of(handle: &Handle, question: serde_json::Value) -> Answer<'_, serde_json::Value> {
    Box::pin(async move {
        let partner = lookup::field(&question, "partner")?.to_string();
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(
                "SELECT record::id(id) AS id, description,
                     receivedAt ?? <datetime>'2026-01-09T22:30:00Z' AS receivedAt FROM sample
                 WHERE partner = $partner ORDER BY id DESC",
            )
            .bind(("partner", partner))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(serde_json::json!({ "rows": rows }))
    })
}

/// `{ id }` → the customer the sample is for, or null.
fn partner_of(handle: &Handle, question: serde_json::Value) -> Answer<'_, serde_json::Value> {
    Box::pin(async move {
        let id = lookup::field(&question, "id")?.to_string();
        let found: Vec<serde_json::Value> = handle
            .conn()
            .query("SELECT VALUE partner FROM sample WHERE record::id(id) = $id")
            .bind(("id", id))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(found.into_iter().next().unwrap_or_default())
    })
}

/// `{ sample }` → the sample's report, one line.
fn report(_: &Handle, question: serde_json::Value) -> Answer<'_, serde_json::Value> {
    Box::pin(async move {
        let sample = lookup::field(&question, "sample")?;
        Ok(serde_json::json!({ "rows": [{ "sample": sample }] }))
    })
}

fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    registry.add(xlarge_module_partners::actions::definitions())?;
    registry.add(xlarge_module_customer_portal::actions::definitions())?;
    Ok(registry)
}

/// A link issued for this customer, opened the way a customer's browser opens
/// it: the session it gives, as a context.
async fn following(world: &World, link: &str) -> Result<Ctx> {
    let opened = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": link })).expect("a link"),
    )
    .await?;
    let token = opened.session["token"]
        .as_str()
        .expect("a session")
        .to_string();
    Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await
}

async fn issued(world: &World, partner: &str) -> Result<String> {
    let issued = actions::issue(
        &world.staff,
        serde_json::from_value(serde_json::json!({ "partner": partner })).expect("a partner"),
    )
    .await?;
    assert!(issued.secret_link.ends_with(&issued.secret));
    Ok(issued.secret_link)
}

fn code(outcome: Result<serde_json::Value>) -> String {
    match outcome {
        Err(AppError { code, .. }) => code,
        Ok(answer) => panic!("it went through: {answer}"),
    }
}

/// **A customer sees their own and nothing else.** Their samples, and not the
/// other customer's; their report, and the other customer's sample is not
/// found — the same answer as one nobody has. A portal session may call the
/// portal and nothing else, and the laboratory's own people cannot call the
/// portal as if they were a customer.
#[tokio::test]
async fn a_customer_reads_their_own_samples_and_nothing_else() -> Result<()> {
    let world = ready().await?;
    let registry = registry()?;
    let link = issued(&world, &world.ours.0).await?;
    let customer = following(&world, &link).await?;
    assert_eq!(
        customer.principal().portal.as_deref(),
        Some(world.ours.0.as_str())
    );

    let listed = registry
        .call(&customer, "customer_portal.samples", serde_json::json!({}))
        .await?;
    let rows = listed["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["id"], serde_json::json!(world.ours.1));
    // Half past ten at night in UTC is already the next day in Istanbul.
    assert_eq!(rows[0]["receivedOn"], "2026-01-10");

    registry
        .call(
            &customer,
            "customer_portal.report",
            serde_json::json!({ "sample": world.ours.1 }),
        )
        .await?;
    assert_eq!(
        code(
            registry
                .call(
                    &customer,
                    "customer_portal.report",
                    serde_json::json!({ "sample": world.theirs.1 }),
                )
                .await
        ),
        "customer_portal.no_such_sample"
    );

    // Outside the portal, a portal session is refused, reads and writes alike.
    for (action, input) in [
        ("partners.list", serde_json::json!({})),
        ("partners.get", serde_json::json!({ "id": world.ours.0 })),
        ("customer_portal.links", serde_json::json!({})),
        (
            "customer_portal.issue",
            serde_json::json!({ "partner": world.ours.0 }),
        ),
    ] {
        assert_eq!(
            code(registry.call(&customer, action, input).await),
            "portal.not_allowed",
            "{action}"
        );
    }
    // And the portal is not the laboratory's own door.
    assert_eq!(
        code(
            registry
                .call(
                    &world.staff,
                    "customer_portal.samples",
                    serde_json::json!({})
                )
                .await
        ),
        "portal.only_for_a_customer"
    );
    Ok(())
}

/// **One live link per customer, and a link withdrawn opens nothing.** A link
/// issued again replaces the one before it, and whoever opened the old one is
/// out; a withdrawn link, one nobody issued and a mangled one are all the same
/// refusal (invariant 873).
// invariant 873
#[tokio::test]
async fn a_link_replaced_or_withdrawn_opens_nothing() -> Result<()> {
    let world = ready().await?;
    let first = issued(&world, &world.ours.0).await?;
    let opened = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": first })).expect("a link"),
    )
    .await?;
    let old_session = opened.session["token"]
        .as_str()
        .expect("a session")
        .to_string();

    let second = issued(&world, &world.ours.0).await?;
    for dead in [first.as_str(), "nosuchlink", "/#portal="] {
        let refused = actions::open(
            &world.handle,
            serde_json::from_value(serde_json::json!({ "link": dead })).expect("a link"),
        )
        .await;
        assert_eq!(
            refused.err().map(|err| err.code),
            Some("customer_portal.no_such_link".to_string()),
            "{dead}"
        );
    }
    assert!(
        Ctx::open(&world.db, &Store::in_memory(), "acme", &old_session)
            .await
            .is_err(),
        "the session a replaced link opened is still open"
    );
    following(&world, &second).await?;

    actions::withdraw(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "partner": world.ours.0 })).expect("a partner"),
    )
    .await?;
    let refused = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": second })).expect("a link"),
    )
    .await;
    assert_eq!(
        refused.err().map(|err| err.code),
        Some("customer_portal.no_such_link".to_string())
    );

    // Kept, never removed; the secret is nowhere in the list.
    let listed = actions::links(&world.handle, Default::default()).await?;
    assert_eq!(listed.rows.len(), 2);
    assert!(listed.rows.iter().all(|link| link.withdrawn_at.is_some()));
    let text = serde_json::to_string(&listed).expect("json");
    assert!(!text.contains(second.trim_start_matches("/#portal=")));
    let removed = world
        .handle
        .conn()
        .query("DELETE portal_link")
        .await
        .and_then(|mut r| r.take::<Vec<serde_json::Value>>(0));
    assert!(removed.is_err(), "a link was removed");
    Ok(())
}

/// A customer's live link opens their samples to whoever holds it, so the
/// chain — append-only, in every takeout and backup — keeps neither the link
/// nor its secret: only that one was issued, for whom, and until when.
#[tokio::test]
async fn the_chain_never_keeps_a_live_portal_link() -> Result<()> {
    let world = ready().await?;
    let registry = registry()?;
    let answered = registry
        .call(
            &world.staff,
            "customer_portal.issue",
            serde_json::json!({ "partner": world.ours.0 }),
        )
        .await?;
    let secret = answered["secret"]
        .as_str()
        .expect("the secret, shown once")
        .to_string();
    assert!(
        answered["secretLink"]
            .as_str()
            .expect("the link, shown once")
            .ends_with(&secret)
    );
    // Issued again: the chain says which link this one replaced.
    let again = registry
        .call(
            &world.staff,
            "customer_portal.issue",
            serde_json::json!({ "partner": world.ours.0 }),
        )
        .await?;
    assert_eq!(again["replaced"], answered["link"]);
    let entries: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query(
            "SELECT seq, input, before, after FROM audit WHERE action = 'customer_portal.issue'
             ORDER BY seq",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[1]["before"]["id"], answered["link"],
        "{}",
        entries[1]
    );
    let written = serde_json::to_string(&entries).expect("text");
    for secret in [
        secret.as_str(),
        again["secret"].as_str().expect("the second"),
    ] {
        assert!(
            !written.contains(secret),
            "the chain kept a live portal secret: {written}"
        );
    }
    Ok(())
}

/// A link lives ninety days from the day it is issued, and one past its day
/// opens nothing (invariant 873's third way to be dead; the phase-3 audit).
#[tokio::test]
async fn a_link_past_its_ninetieth_day_opens_nothing() -> Result<()> {
    let world = ready().await?;
    let link = issued(&world, &world.ours.0).await?;
    let listed = actions::links(&world.handle, Default::default()).await?;
    let lives = listed.rows[0].expires_at - listed.rows[0].issued_at;
    // To the second, less the moment between reading the clock and writing
    // the row.
    let off = (lives - chrono::Duration::days(actions::LINK_DAYS)).num_seconds();
    assert!(off.abs() < 60, "a link lives {lives:?}");
    assert_eq!(actions::LINK_DAYS, 90);

    following(&world, &link).await?;

    // A day is written once, so a link past it is made the way a restore of
    // an old one would bring it back: its secret known, its day gone.
    let (secret, kept) = xlarge_platform::identity::new_link_secret();
    world
        .handle
        .conn()
        .query(
            "UPDATE portal_link SET withdrawn_at = time::now();
             CREATE portal_link SET partner = type::record('partner', $partner),
                 secret_hash = $hash, expires_at = time::now() - 1s,
                 issued_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
        )
        .bind(("partner", world.ours.0.clone()))
        .bind(("hash", kept))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let refused = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": secret })).expect("a link"),
    )
    .await;
    assert_eq!(
        refused.err().map(|err| err.code),
        Some("customer_portal.no_such_link".to_string())
    );
    Ok(())
}

/// A link withdrawn in the very moment it is being opened does not leave a
/// session behind for eight hours: the opening asks again once its session
/// exists, and ends it (the phase-3 audit).
#[tokio::test]
async fn a_link_withdrawn_while_it_opens_leaves_no_session() -> Result<()> {
    let world = ready().await?;
    let link = issued(&world, &world.ours.0).await?;
    // The withdrawal lands between the opening's read and its session: here,
    // as the session is written.
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT withdrawn_meanwhile ON TABLE session
                 WHEN $event = \"CREATE\" AND $after.kind = 'portal'
                 THEN { UPDATE portal_link SET withdrawn_at = time::now() WHERE withdrawn_at IS NONE }",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let refused = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": link })).expect("a link"),
    )
    .await;
    assert_eq!(
        refused.err().map(|err| err.code),
        Some("customer_portal.no_such_link".to_string())
    );
    let live: Option<i64> = world
        .handle
        .conn()
        .query("RETURN count(SELECT id FROM session WHERE kind = 'portal' AND revoked_at IS NONE)")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(live, Some(0), "a session outlived the link that opened it");
    Ok(())
}

/// Two companies in one workspace: the clerk in `the` only, and another
/// manager in `subsidiary` only.
struct TwoCompanies {
    world: World,
    other: Ctx,
    clerk: String,
}

async fn two_companies() -> Result<TwoCompanies> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let clerk: Option<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM app_user WHERE email = 'clerk@example.com' LIMIT 1",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let clerk = clerk.expect("the clerk");
    identity::add_company_member(&world.handle, "the", &clerk).await?;
    let other_id = identity::create_user(
        &world.handle,
        NewUser {
            email: "other@example.com".into(),
            name: "Another manager".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?
    .id;
    identity::add_company_member(&world.handle, "subsidiary", &other_id).await?;
    let grant =
        identity::sign_in(&world.handle, "other@example.com", "a long enough password").await?;
    let other = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok(TwoCompanies {
        world,
        other,
        clerk,
    })
}

/// An issued invoice for this customer in this company, with no line.
async fn an_invoice(
    handle: &Handle,
    id: &str,
    company: &str,
    partner: &str,
    by: &str,
    number: &str,
) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE type::record('invoice', $id) SET
                 number = $number, profile = 'earsiv', state = 'issued', kind = 'sale',
                 partner = type::record('partner', $partner),
                 company = type::record('company', $company),
                 currency = 'TRY', base_currency = 'TRY', places = 2,
                 written_on = '2026-11-20', issued_on = '2026-11-20',
                 due_on = '2026-12-20', payment_days = 30,
                 customer_name = 'Acme Kimya', customer_country = 'TR',
                 created_by = type::record('app_user', $by), version = 1",
        )
        .bind(("id", id.to_string()))
        .bind(("number", number.to_string()))
        .bind(("partner", partner.to_string()))
        .bind(("company", company.to_string()))
        .bind(("by", by.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// One link per company for the same customer, and each session sees only
/// the invoices of its own company. Withdrawing one link leaves the other.
#[tokio::test]
async fn a_portal_link_and_its_session_stay_in_the_issuing_company() -> Result<()> {
    let two = two_companies().await?;
    let world = &two.world;
    let registry = registry()?;
    xlarge_module_invoice::migrate(&world.handle).await?;

    let a_link = issued(world, &world.ours.0).await?;
    let b_link = actions::issue(
        &two.other,
        serde_json::from_value(serde_json::json!({ "partner": world.ours.0 })).expect("a partner"),
    )
    .await?
    .secret_link;

    // Both links are live: one company does not end the other link.
    let a = following(world, &a_link).await?;
    let b = following(world, &b_link).await?;

    an_invoice(
        &world.handle,
        "portal_a",
        "the",
        &world.ours.0,
        &two.clerk,
        "POR2026000000001",
    )
    .await?;
    an_invoice(
        &world.handle,
        "portal_b",
        "subsidiary",
        &world.ours.0,
        &two.clerk,
        "POR2026000000002",
    )
    .await?;

    let seen = registry
        .call(&a, "customer_portal.invoices", serde_json::json!({}))
        .await?;
    let ids: Vec<&str> = seen["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["portal_a"], "another company invoice was visible");

    let seen = registry
        .call(&b, "customer_portal.invoices", serde_json::json!({}))
        .await?;
    let ids: Vec<&str> = seen["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["portal_b"], "another company invoice was visible");

    let listed = registry
        .call(&world.staff, "customer_portal.links", serde_json::json!({}))
        .await?;
    assert_eq!(
        listed["rows"].as_array().expect("rows").len(),
        1,
        "another company link was listed"
    );

    registry
        .call(
            &world.staff,
            "customer_portal.withdraw",
            serde_json::json!({ "partner": world.ours.0 }),
        )
        .await?;
    following(world, &b_link).await?;
    let dead = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": a_link })).expect("a link"),
    )
    .await;
    assert_eq!(
        dead.err().map(|err| err.code),
        Some("customer_portal.no_such_link".to_string())
    );
    Ok(())
}

/// How a workspace from before links had a company reaches this build.
#[derive(Clone, Copy, Debug)]
enum Arrives {
    /// Upgraded in place: the module asks to be applied again.
    Upgraded,
    /// Restored from a takeout, which says nothing about what was applied.
    Restored,
}

/// A link written before `company` existed takes the issuing member company
/// when that member belongs to exactly one company, otherwise `company:the`.
/// Every portal session open at that moment is ended. The workspace never had
/// the field, so nothing records that it was looked at; upgraded in place and
/// restored from a takeout alike.
#[tokio::test]
async fn old_portal_links_migrate_to_the_issuing_members_company() -> Result<()> {
    for arrives in [Arrives::Upgraded, Arrives::Restored] {
        old_links_take_their_company(arrives).await?;
    }
    Ok(())
}

/// Put the table back the way a workspace from before links had a company has
/// it: no company, no live key, and the module asking to be applied again.
async fn before_links_had_a_company(handle: &Handle) -> Result<()> {
    run(
        handle,
        "REMOVE INDEX IF EXISTS portal_link_one_live ON portal_link;
         REMOVE INDEX IF EXISTS portal_link_partner ON portal_link;
         REMOVE FIELD IF EXISTS live_key ON portal_link;
         REMOVE FIELD IF EXISTS company ON portal_link;
         DELETE type::record('_default_filled', ['portal_link', 'company']);
         UPDATE _schema_version:customer_portal SET fingerprint = NONE;",
    )
    .await
}

async fn run(handle: &Handle, statements: &'static str) -> Result<()> {
    handle
        .conn()
        .query(statements)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn old_links_take_their_company(arrives: Arrives) -> Result<()> {
    let two = two_companies().await?;
    let world = &two.world;
    let only_b = identity::create_user(
        &world.handle,
        NewUser {
            email: "onlyb@example.com".into(),
            name: "Only B".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?
    .id;
    identity::add_company_member(&world.handle, "subsidiary", &only_b).await?;

    before_links_had_a_company(&world.handle).await?;

    let (_, hash_a) = identity::new_link_secret();
    let (_, hash_b) = identity::new_link_secret();
    world
        .handle
        .conn()
        .query(
            "CREATE portal_link:old_a SET partner = type::record('partner', $a),
                 secret_hash = $hash_a, expires_at = time::now() + 90d,
                 issued_by = type::record('app_user', $by_a);
             CREATE portal_link:old_b SET partner = type::record('partner', $b),
                 secret_hash = $hash_b, expires_at = time::now() + 90d,
                 issued_by = type::record('app_user', $by_b);",
        )
        .bind(("a", world.ours.0.clone()))
        .bind(("b", world.theirs.0.clone()))
        .bind(("hash_a", hash_a))
        .bind(("hash_b", hash_b))
        .bind(("by_a", two.clerk.clone()))
        .bind(("by_b", only_b))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let (token, _) = identity::open_portal_session(&world.handle, "customer:old").await?;
    if matches!(arrives, Arrives::Restored) {
        xlarge_platform::schema::carried_before(&world.handle, &["customer_portal".into()]).await?;
    }
    xlarge_module_customer_portal::migrate(&world.handle).await?;

    let companies: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM portal_link ORDER BY id")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(companies, vec!["the", "subsidiary"], "{arrives:?}");

    let live: Option<i64> = world
        .handle
        .conn()
        .query("RETURN count(SELECT id FROM session WHERE kind = 'portal' AND revoked_at IS NONE)")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        live,
        Some(0),
        "a portal session outlived the migration: {arrives:?}"
    );
    assert!(
        Ctx::open(&world.db, &Store::in_memory(), "acme", &token)
            .await
            .is_err(),
        "the session an old link opened still works"
    );

    // Applying it again changes nothing.
    xlarge_module_customer_portal::migrate(&world.handle).await?;
    let again: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM portal_link ORDER BY id")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(again, companies);
    Ok(())
}

/// A link from before links had a company, issued by the other company's
/// manager for our customer, and the session the customer opened with it.
async fn an_old_link_and_its_session(two: &TwoCompanies) -> Result<(String, String)> {
    let world = &two.world;
    before_links_had_a_company(&world.handle).await?;
    let (secret, hash) = identity::new_link_secret();
    world
        .handle
        .conn()
        .query(
            "CREATE portal_link:old SET partner = type::record('partner', $partner),
                 secret_hash = $hash, expires_at = time::now() + 90d,
                 issued_by = (SELECT VALUE id FROM app_user WHERE email = 'other@example.com')[0]",
        )
        .bind(("partner", world.ours.0.clone()))
        .bind(("hash", hash))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let token = opened(world, &secret).await?;
    assert!(
        admits(world, &token).await,
        "the session is open before the upgrade"
    );
    Ok((secret, token))
}

/// The token a customer's browser is given for this link.
async fn opened(world: &World, secret: &str) -> Result<String> {
    let opened = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": secret })).expect("a link"),
    )
    .await?;
    Ok(opened.session["token"]
        .as_str()
        .expect("a session")
        .to_string())
}

/// Whether this token still opens the workspace.
async fn admits(world: &World, token: &str) -> bool {
    Ctx::open(&world.db, &Store::in_memory(), "acme", token)
        .await
        .is_ok()
}

/// The upgrade stopped by the failure a test put in its way, and nothing else.
async fn the_upgrade_stops(world: &World) {
    let stopped = xlarge_module_customer_portal::migrate(&world.handle)
        .await
        .expect_err("the upgrade went through a write that was refused");
    assert_eq!(stopped.code, "test.the_disk_is_full");
}

async fn company_of_the_old_link(handle: &Handle) -> Result<Option<String>> {
    handle
        .conn()
        .query(
            "LET $company = portal_link:old.company;
             RETURN IF $company = NONE THEN NONE ELSE record::id($company) END;",
        )
        .await
        .map_err(AppError::from)?
        .take(1)
        .map_err(AppError::from)
}

/// The sessions could not be ended: the next start ends them. A start after
/// that, a later version of the schema included, signs nobody out.
#[tokio::test]
async fn an_upgrade_that_could_not_end_the_sessions_ends_them_at_the_next_start() -> Result<()> {
    let two = two_companies().await?;
    let world = &two.world;
    let (secret, token) = an_old_link_and_its_session(&two).await?;
    run(
        &world.handle,
        r#"DEFINE EVENT a_full_disk ON TABLE session WHEN $event = "UPDATE"
           THEN { THROW '{"code":"test.the_disk_is_full"}' }"#,
    )
    .await?;
    the_upgrade_stops(world).await;
    run(&world.handle, "REMOVE EVENT a_full_disk ON TABLE session").await?;

    xlarge_module_customer_portal::migrate(&world.handle).await?;
    assert!(
        !admits(world, &token).await,
        "a session opened before the upgrade outlived it"
    );
    assert_eq!(
        company_of_the_old_link(&world.handle).await?.as_deref(),
        Some("subsidiary")
    );

    let after = opened(world, &secret).await?;
    run(
        &world.handle,
        "UPDATE _schema_version:customer_portal SET fingerprint = NONE",
    )
    .await?;
    xlarge_module_customer_portal::migrate(&world.handle).await?;
    assert!(
        admits(world, &after).await,
        "a later version signed a customer out"
    );
    Ok(())
}

/// The links could not be given a company, and the schema was recorded as
/// applied meanwhile: the next start still gives them one, so the company
/// that issued a link can withdraw it, and ends the sessions.
#[tokio::test]
async fn an_upgrade_that_could_not_place_the_links_places_them_at_the_next_start() -> Result<()> {
    let two = two_companies().await?;
    let world = &two.world;
    let (secret, token) = an_old_link_and_its_session(&two).await?;
    run(
        &world.handle,
        r#"DEFINE EVENT a_full_disk ON TABLE portal_link WHEN $event = "UPDATE"
           THEN { THROW '{"code":"test.the_disk_is_full"}' }"#,
    )
    .await?;
    // An index is built behind the server, and the schema is recorded by the
    // first start that finds it built.
    let until = tokio::time::Instant::now() + xlarge_platform::db::TEST_BUDGET;
    // bounded: the assert below fails once TEST_BUDGET has passed
    loop {
        the_upgrade_stops(world).await;
        let recorded: Option<bool> = world
            .handle
            .conn()
            .query("RETURN _schema_version:customer_portal.fingerprint != NONE")
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        if recorded == Some(true) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < until,
            "the schema was never recorded as applied"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    run(
        &world.handle,
        "REMOVE EVENT a_full_disk ON TABLE portal_link",
    )
    .await?;

    xlarge_module_customer_portal::migrate(&world.handle).await?;
    assert_eq!(
        company_of_the_old_link(&world.handle).await?.as_deref(),
        Some("subsidiary"),
        "the link has no company, or not its issuer's"
    );
    assert!(
        !admits(world, &token).await,
        "a session opened before the upgrade outlived it"
    );

    let withdrawn = actions::withdraw(
        two.other.handle(),
        serde_json::from_value(serde_json::json!({ "partner": world.ours.0 })).expect("a partner"),
    )
    .await?;
    assert!(
        withdrawn.is_some(),
        "the company that issued the link cannot withdraw it"
    );
    let dead = opened(world, &secret).await;
    assert_eq!(
        dead.err().map(|err| err.code),
        Some("customer_portal.no_such_link".to_string())
    );
    Ok(())
}

/// **The day a sample arrived is the workspace's day.** A timestamp is read in
/// the workspace's zone, whatever offset it was written with; a plain date is
/// that date already; and what is no time at all shows no day.
#[tokio::test]
async fn the_day_received_is_the_workspace_s_day() -> Result<()> {
    let world = ready().await?;
    let registry = registry()?;
    let link = issued(&world, &world.ours.0).await?;
    let customer = following(&world, &link).await?;
    for (given, day) in [
        ("2026-01-09T20:59:59Z", serde_json::json!("2026-01-09")),
        ("2026-01-09T21:00:00Z", serde_json::json!("2026-01-10")),
        ("2026-01-09T22:30:00Z", serde_json::json!("2026-01-10")),
        ("2026-01-09T18:30:00-05:00", serde_json::json!("2026-01-10")),
        ("2026-01-09", serde_json::json!("2026-01-09")),
        ("yesterday", serde_json::Value::Null),
    ] {
        world
            .handle
            .conn()
            .query("UPDATE type::record('sample', $id) SET receivedAt = $at")
            .bind(("id", world.ours.1.clone()))
            .bind(("at", given))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        let listed = registry
            .call(&customer, "customer_portal.samples", serde_json::json!({}))
            .await?;
        assert_eq!(listed["rows"][0]["receivedOn"], day, "{given}");
    }
    Ok(())
}
