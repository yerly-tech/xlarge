//! Lead mining and a website visitor's reveal (spec 192, `crm_iap_mine` and
//! `website_crm_iap_reveal`): each port against a fake, a missing key or an
//! empty wallet making no useful call, a duplicate not written twice, and one
//! credit per lead found.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use xlarge_module_crm::mine::{self, Filters, Mine, Mined};
use xlarge_module_crm::reveal::{self, Company, Reveal};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";

static MINE_LOCK: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));
static REVEAL_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

struct FakeMine {
    leads: Mutex<Vec<Mined>>,
    calls: AtomicUsize,
}

impl Mine for FakeMine {
    fn find<'a>(
        &'a self,
        _filters: &'a Filters,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<Mined>>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let leads = self.leads.lock().expect("leads").clone();
        Box::pin(async move { Ok(leads) })
    }
}

static MINE: LazyLock<FakeMine> = LazyLock::new(|| FakeMine {
    leads: Mutex::new(Vec::new()),
    calls: AtomicUsize::new(0),
});

struct FakeReveal {
    company: Mutex<Option<Company>>,
    calls: AtomicUsize,
}

impl Reveal for FakeReveal {
    fn lookup<'a>(
        &'a self,
        _ip: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<Company>>> + Send + 'a>>
    {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let company = self.company.lock().expect("company").clone();
        Box::pin(async move { Ok(company) })
    }
}

static REVEAL: LazyLock<FakeReveal> = LazyLock::new(|| FakeReveal {
    company: Mutex::new(None),
    calls: AtomicUsize::new(0),
});

struct Ready {
    handle: Handle,
    owner: Ctx,
    registry: Registry,
}

async fn ready() -> Result<Ready> {
    mine::wire(&*MINE);
    reveal::wire(&*REVEAL);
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
    xlarge_platform::entitlement::grant(&db, "acme", "crm", Some("for a test".into()), None)
        .await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_crm::migrate(&handle).await?;
    xlarge_module_crm::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@acme.com", PASSWORD).await?;
    let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_crm::actions::definitions())?;
    Ok(Ready {
        handle,
        owner,
        registry,
    })
}

fn company(name: &str) -> Mined {
    Mined {
        company: name.into(),
        email: Some(format!(
            "{}@example.test",
            name.to_lowercase().replace(' ', "-")
        )),
        ..Mined::default()
    }
}

#[tokio::test]
async fn a_mine_run_writes_a_new_company_once_and_spends_a_credit_each() -> Result<()> {
    let _guard = MINE_LOCK.lock().await;
    let ready = ready().await?;
    xlarge_module_partners::credits::top_up(&ready.handle, 100, None, None).await?;
    xlarge_module_partners::actions::create(
        &ready.handle,
        xlarge_module_partners::model::NewPartner {
            name: "Known Partner".into(),
            ..Default::default()
        },
    )
    .await?;
    *MINE.leads.lock().expect("leads") = vec![
        company("Known Partner"),
        company("Known Lead"),
        company("Brand New Co"),
    ];
    MINE.calls.store(0, Ordering::SeqCst);
    *MINE.leads.lock().expect("leads") = vec![company("Known Partner"), company("Brand New Co")];
    // A lead already on the pipeline, which is the second duplicate.
    xlarge_module_crm::pipeline::create(
        &ready.owner,
        xlarge_module_crm::model::NewLead {
            title: "Known Lead".into(),
            ..Default::default()
        },
    )
    .await?;

    let answer = ready
        .registry
        .call(
            &ready.owner,
            "crm.mine",
            serde_json::json!({"country": "TR", "sector": "software", "size": "11-50", "role": "owner"}),
        )
        .await?;
    assert_eq!(answer["found"], 2);
    assert_eq!(answer["created"], 1);
    assert_eq!(answer["skipped"], 1);
    assert_eq!(answer["charged"], 20);
    assert_eq!(MINE.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        80
    );
    let source: Option<String> = {
        let mut response = ready
            .handle
            .conn()
            .query("SELECT VALUE source FROM crm_lead WHERE title = 'Brand New Co'")
            .await
            .map_err(xlarge_platform::AppError::from)?;
        response.take(0).map_err(xlarge_platform::AppError::from)?
    };
    assert_eq!(source.as_deref(), Some("mined"));
    Ok(())
}

#[tokio::test]
async fn an_empty_wallet_refuses_a_mine_run_before_the_provider() -> Result<()> {
    let _guard = MINE_LOCK.lock().await;
    let ready = ready().await?;
    *MINE.leads.lock().expect("leads") = vec![company("Never Asked")];
    MINE.calls.store(0, Ordering::SeqCst);
    assert_eq!(
        ready
            .registry
            .call(
                &ready.owner,
                "crm.mine",
                serde_json::json!({"country": "TR"})
            )
            .await
            .expect_err("empty wallet")
            .code,
        "partners.credits_empty"
    );
    assert_eq!(MINE.calls.load(Ordering::SeqCst), 0, "no provider call");
    Ok(())
}

/// The credit is spent and the reply is lost. The next run for the same company
/// does not spend another.
#[tokio::test]
async fn a_mine_whose_charge_was_not_confirmed_does_not_charge_twice() -> Result<()> {
    mine_after_lost_reply(|body| body.contains("CREATE credit_entry")).await
}

#[tokio::test]
async fn a_mine_whose_mark_lost_its_reply_spends_one_credit_on_retry() -> Result<()> {
    mine_after_lost_reply(|body| body.contains("CREATE crm_credit_once")).await
}

async fn mine_after_lost_reply(at: fn(&str) -> bool) -> Result<()> {
    let _guard = MINE_LOCK.lock().await;
    let ready = ready().await?;
    xlarge_module_partners::credits::top_up(&ready.handle, 100, None, None).await?;
    let mut found = company("Lost Reply Co");
    found.external_id = Some("lost-reply-co".into());
    *MINE.leads.lock().expect("leads") = vec![found];
    let filters = serde_json::json!({"country": "TR"});
    let unsure = xlarge_platform::db::reply_lost(
        at,
        ready
            .registry
            .call(&ready.owner, "crm.mine", filters.clone()),
    )
    .await
    .expect_err("the reply was lost");
    assert!(unsure.outcome_is_unknown(), "{unsure:?}");
    let mark_only = at("CREATE crm_credit_once");
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        if mark_only { 100 } else { 90 }
    );
    let retried = ready
        .registry
        .call(&ready.owner, "crm.mine", filters)
        .await?;
    assert_eq!(retried["charged"], if mark_only { 10 } else { 0 });
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        90,
        "one charge for the company"
    );
    Ok(())
}

/// A company the provider named is charged once. A lead that cannot be stored
/// still keeps that charge, and the next run does not take it again.
#[tokio::test]
async fn a_mine_charges_a_company_once_even_when_the_lead_is_not_stored() -> Result<()> {
    let _guard = MINE_LOCK.lock().await;
    let ready = ready().await?;
    xlarge_module_partners::credits::top_up(&ready.handle, 100, None, None).await?;
    let mut too_long = company("Long Co");
    too_long.company = "L".repeat(201);
    too_long.external_id = Some("long-co".into());
    *MINE.leads.lock().expect("leads") = vec![too_long];
    MINE.calls.store(0, Ordering::SeqCst);
    let filters = serde_json::json!({"country": "TR"});
    assert!(
        ready
            .registry
            .call(&ready.owner, "crm.mine", filters.clone())
            .await
            .is_err(),
        "a title past 200 characters is not a lead"
    );
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        90,
        "the company was charged once"
    );
    assert!(
        ready
            .registry
            .call(&ready.owner, "crm.mine", filters)
            .await
            .is_err(),
        "it still cannot be stored"
    );
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        90,
        "the same company is not charged again"
    );

    *MINE.leads.lock().expect("leads") = vec![company("Brand New Co")];
    let first = ready
        .registry
        .call(
            &ready.owner,
            "crm.mine",
            serde_json::json!({"country": "TR"}),
        )
        .await?;
    assert_eq!(first["created"], 1);
    assert_eq!(first["charged"], 10);
    let second = ready
        .registry
        .call(
            &ready.owner,
            "crm.mine",
            serde_json::json!({"country": "TR"}),
        )
        .await?;
    assert_eq!(second["created"], 0);
    assert_eq!(second["skipped"], 1);
    assert_eq!(second["charged"], 0);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        80
    );
    Ok(())
}

#[tokio::test]
async fn a_visitor_is_looked_up_once_and_never_as_a_person() -> Result<()> {
    let _guard = REVEAL_LOCK.lock().await;
    let ready = ready().await?;
    xlarge_module_partners::credits::top_up(&ready.handle, 100, None, None).await?;
    *REVEAL.company.lock().expect("company") = Some(Company {
        name: "Visitor Co".into(),
        domain: Some("visitor.example".into()),
        country: Some("TR".into()),
        business: true,
        ..Company::default()
    });
    REVEAL.calls.store(0, Ordering::SeqCst);
    ready
        .registry
        .call(
            &ready.owner,
            "crm.set_reveal",
            serde_json::json!({"open": true, "version": 0}),
        )
        .await?;
    ready
        .registry
        .call(
            &ready.owner,
            "crm.add_reveal_rule",
            serde_json::json!({"country": "TR", "page": "/pricing"}),
        )
        .await?;

    let first = ready
        .registry
        .call(
            &ready.owner,
            "crm.reveal_visitor",
            serde_json::json!({"ip": "93.184.216.34", "page": "/pricing/plans", "country": "TR"}),
        )
        .await?;
    assert!(first["lead"].is_string(), "{first}");
    assert_eq!(REVEAL.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        95
    );

    // The same address again: the cached answer is used, the lead is known,
    // and neither the provider nor the wallet is asked again.
    let second = ready
        .registry
        .call(
            &ready.owner,
            "crm.reveal_visitor",
            serde_json::json!({"ip": "93.184.216.34", "page": "/pricing/plans", "country": "TR"}),
        )
        .await?;
    assert_eq!(second["reason"], "known");
    assert_eq!(REVEAL.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&ready.handle)
            .await?
            .left,
        95
    );

    // A page no rule names calls nobody.
    let skipped = ready
        .registry
        .call(
            &ready.owner,
            "crm.reveal_visitor",
            serde_json::json!({"ip": "93.184.216.35", "page": "/about", "country": "TR"}),
        )
        .await?;
    assert_eq!(skipped["reason"], "rule");
    assert_eq!(REVEAL.calls.load(Ordering::SeqCst), 1);

    // A private address is not a business range, even when a rule matches.
    assert_eq!(
        ready
            .registry
            .call(
                &ready.owner,
                "crm.reveal_visitor",
                serde_json::json!({"ip": "10.0.0.1", "page": "/pricing", "country": "TR"}),
            )
            .await
            .expect_err("private")
            .code,
        "crm.reveal_not_business"
    );
    assert_eq!(REVEAL.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

/// A provider miss, and an answer that is not a business, are kept. The next
/// view of that address does not call out again.
#[tokio::test]
async fn a_miss_and_a_home_are_remembered_and_not_asked_again() -> Result<()> {
    let _guard = REVEAL_LOCK.lock().await;
    let ready = ready().await?;
    *REVEAL.company.lock().expect("company") = None;
    REVEAL.calls.store(0, Ordering::SeqCst);
    ready
        .registry
        .call(
            &ready.owner,
            "crm.set_reveal",
            serde_json::json!({"open": true, "version": 0}),
        )
        .await?;
    ready
        .registry
        .call(
            &ready.owner,
            "crm.add_reveal_rule",
            serde_json::json!({"country": "TR", "page": "/pricing"}),
        )
        .await?;

    let miss = ready
        .registry
        .call(
            &ready.owner,
            "crm.reveal_visitor",
            serde_json::json!({"ip": "93.184.216.50", "page": "/pricing", "country": "TR"}),
        )
        .await?;
    assert_eq!(miss["reason"], "unknown");
    assert!(miss["lead"].is_null(), "{miss}");
    assert_eq!(REVEAL.calls.load(Ordering::SeqCst), 1);
    let miss_again = ready
        .registry
        .call(
            &ready.owner,
            "crm.reveal_visitor",
            serde_json::json!({"ip": "93.184.216.50", "page": "/pricing", "country": "TR"}),
        )
        .await?;
    assert_eq!(miss_again["reason"], "unknown");
    assert_eq!(
        REVEAL.calls.load(Ordering::SeqCst),
        1,
        "a miss is not asked again"
    );

    *REVEAL.company.lock().expect("company") = Some(Company {
        name: "A Home".into(),
        business: false,
        ..Company::default()
    });
    let home = ready
        .registry
        .call(
            &ready.owner,
            "crm.reveal_visitor",
            serde_json::json!({"ip": "93.184.216.51", "page": "/pricing", "country": "TR"}),
        )
        .await?;
    assert_eq!(home["reason"], "not_business");
    assert!(home["lead"].is_null(), "{home}");
    assert_eq!(REVEAL.calls.load(Ordering::SeqCst), 2);
    let home_again = ready
        .registry
        .call(
            &ready.owner,
            "crm.reveal_visitor",
            serde_json::json!({"ip": "93.184.216.51", "page": "/pricing", "country": "TR"}),
        )
        .await?;
    assert_eq!(home_again["reason"], "not_business");
    assert_eq!(
        REVEAL.calls.load(Ordering::SeqCst),
        2,
        "a home address is not asked again"
    );
    Ok(())
}
