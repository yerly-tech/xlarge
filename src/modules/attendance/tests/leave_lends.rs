//! What a leave lends is lent when it is asked for: the module keeps whose
//! session that was until the leave is decided, and says to whoever approves
//! when nothing will be, or was, lent.

use xlarge_module_attendance::model::{Asking, At, Leave, Refusing, Shortening};
use xlarge_module_attendance::{leave, leave_types};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::delegation::{self, Lending};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::{schema, tenant};

const PASSWORD: &str = "a long enough password";
const V115: &str = include_str!("../../../platform/tests/fixtures/tenant-schema-v115.surql");

struct Office {
    db: Db,
    handle: Handle,
    manager: Ctx,
    second: Ctx,
}

async fn empty(db: &Db) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    db.tenant(&TenantId::parse("acme")?).await
}

/// Two managers and a delegate, with the leave types sown: `annual` takes two
/// approvals, `other` takes one.
async fn office() -> Result<Office> {
    let db = Db::in_memory().await?;
    let handle = empty(&db).await?;
    identity::migrate(&handle).await?;
    xlarge_module_attendance::migrate(&handle).await?;
    xlarge_module_attendance::seed(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "attendance", None, None).await?;
    let manager = joins(&db, &handle, "mia@example.com", Role::Manager).await?;
    let second = joins(&db, &handle, "max@example.com", Role::Manager).await?;
    joins(&db, &handle, "ben@example.com", Role::Operator).await?;
    let types = leave_types::types(&handle, true).await?;
    let steps = |key: &str| types.iter().find(|one| one.key == key).map(|one| one.steps);
    assert_eq!(steps("annual"), Some(2));
    assert_eq!(steps("sick"), Some(1));
    Ok(Office {
        db,
        handle,
        manager,
        second,
    })
}

async fn joins(db: &Db, handle: &Handle, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, PASSWORD).await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

impl Office {
    /// An operator signed in with their own password, or with one the manager
    /// gave them.
    async fn operator(&self, email: &str, given: bool) -> Result<Ctx> {
        let own = joins(&self.db, &self.handle, email, Role::Operator).await?;
        if !given {
            return Ok(own);
        }
        let mut registry = Registry::new();
        registry.add(xlarge_platform::actions::definitions())?;
        let password = "a password from mia";
        let input = serde_json::json!({ "email": email, "password": password });
        registry
            .call(&self.manager, "identity.set_password", input)
            .await?;
        let grant = identity::sign_in(&self.handle, email, password).await?;
        Ctx::open(&self.db, &Store::in_memory(), "acme", &grant.token).await
    }

    /// How many leaves the platform keeps a session for.
    async fn kept(&self) -> Result<i64> {
        kept(&self.handle).await
    }

    async fn lent(&self) -> Result<usize> {
        let page = xlarge_platform::page::Page::default();
        Ok(delegation::list(&self.manager, page).await?.rows.len())
    }

    async fn ended(&self, leave: &Leave) -> Result<bool> {
        let id = leave.row.delegation.as_deref().expect("a delegation");
        let row = delegation::get(&self.handle, id).await?;
        Ok(row.ended_at.is_some())
    }
}

async fn kept(handle: &Handle) -> Result<i64> {
    let mut found = handle
        .conn()
        .query("RETURN count(SELECT id FROM delegation_asked)")
        .await
        .map_err(AppError::from)?;
    let count: Option<i64> = found.take(0).map_err(AppError::from)?;
    Ok(count.unwrap_or_default())
}

fn asking(kind: &str, delegate: Option<&str>) -> Asking {
    Asking {
        kind: kind.into(),
        from: "2027-06-14".into(),
        to: "2027-06-18".into(),
        unit: None,
        from_time: None,
        to_time: None,
        half_first: None,
        half_last: None,
        note: None,
        delegate: delegate.map(str::to_string),
    }
}

const BEN: Option<&str> = Some("ben@example.com");

fn at(leave: &Leave) -> At {
    At {
        id: leave.row.id.clone(),
        version: leave.row.version,
    }
}

fn to(leave: &Leave, day: &str) -> Shortening {
    Shortening {
        id: leave.row.id.clone(),
        version: leave.row.version,
        to: day.into(),
    }
}

/// Asked, it lends nothing and is in no list; refused or withdrawn, at the
/// first step or the second, it leaves nothing behind.
#[tokio::test]
async fn a_leave_refused_or_withdrawn_leaves_nothing_behind() -> Result<()> {
    let office = office().await?;
    let ada = office.operator("ada@example.com", true).await?;
    leave::ask(&ada, asking("sick", None)).await?;
    assert_eq!(office.kept().await?, 0, "nobody is named");
    let eda = office.operator("eda@example.com", true).await?;
    for (kind, first_step, refused) in [
        ("sick", false, true),
        ("sick", false, false),
        ("annual", true, true),
        ("annual", true, false),
    ] {
        let mut asked = leave::ask(&eda, asking(kind, BEN)).await?;
        assert!(asked.lends && !asked.lends_nothing);
        assert_eq!((office.kept().await?, office.lent().await?), (1, 0));
        if first_step {
            asked = leave::approve(&office.manager, at(&asked)).await?;
            assert_eq!(asked.row.state, "first_approved");
            assert_eq!((office.kept().await?, office.lent().await?), (1, 0));
        }
        // A stale decision moves nothing.
        let mut stale = at(&asked);
        stale.version += 1;
        let late = leave::withdraw(&eda, stale).await.expect_err("stale");
        assert_eq!(late.code, "attendance.stale");
        assert_eq!(office.kept().await?, 1);
        let over = if refused {
            let no = Refusing {
                id: asked.row.id.clone(),
                version: asked.row.version,
                reason: "Not that week".into(),
            };
            leave::refuse(&office.manager, no).await?
        } else {
            leave::withdraw(&eda, at(&asked)).await?
        };
        assert!(!over.lends && !over.lends_nothing);
        assert_eq!((office.kept().await?, office.lent().await?), (0, 0));
    }
    Ok(())
}

/// Two approvals, and a higher role before both, between them or after them:
/// what the leave lends ends with the password somebody else gave, and
/// whoever approves reads that it lends nothing. One asked in the person's own
/// session lends all the same.
#[tokio::test]
async fn between_two_approvals_a_higher_role_ends_what_was_lent() -> Result<()> {
    let office = office().await?;
    for (n, (given, raised_at)) in [
        (true, 0),
        (true, 1),
        (true, 2),
        (false, 0),
        (false, 1),
        (false, 2),
    ]
    .into_iter()
    .enumerate()
    {
        let email = format!("asks-{n}@example.com");
        let person = office.operator(&email, given).await?;
        let mut leave = leave::ask(&person, asking("annual", BEN)).await?;
        for (step, by) in [&office.manager, &office.second].into_iter().enumerate() {
            if raised_at == step {
                identity::set_role(&office.handle, &email, Role::Owner).await?;
                let seen = leave::leave(by, &leave.row.id).await?;
                assert_eq!(seen.lends_nothing, given, "{email}, before step {step}");
            }
            leave = leave::approve(by, at(&leave)).await?;
            let over = given && raised_at <= step;
            assert_eq!(
                (leave.lends, leave.lends_nothing, leave.delegate_gone),
                (!over, over, false),
                "{email}, step {step}"
            );
        }
        assert_eq!(leave.row.state, "approved");
        if raised_at == 2 {
            assert!(!office.ended(&leave).await?, "{email}: until then");
            identity::set_role(&office.handle, &email, Role::Owner).await?;
        }
        assert_eq!(office.ended(&leave).await?, given, "{email}");
        assert_eq!(office.kept().await?, 0, "the approval took it");
    }
    Ok(())
}

/// A shorter leave keeps the mark, so a higher role after it ends it too, and
/// what has ended stays so.
#[tokio::test]
async fn a_shorter_leave_keeps_whose_session_it_was_asked_in() -> Result<()> {
    let office = office().await?;
    for (email, given) in [("ada@example.com", true), ("eda@example.com", false)] {
        let person = office.operator(email, given).await?;
        let asked = leave::ask(&person, asking("sick", BEN)).await?;
        let approved = leave::approve(&office.manager, at(&asked)).await?;
        let shorter = leave::shorten(&person, to(&approved, "2027-06-17")).await?;
        assert!(shorter.lends && !office.ended(&shorter).await?, "{email}");
        identity::set_role(&office.handle, email, Role::Owner).await?;
        assert_eq!(office.ended(&shorter).await?, given, "{email}");
        let code = identity::request_code(&office.handle, email).await?;
        let code = code.expect("a code").code;
        let grant = identity::sign_in_with_code(&office.handle, email, &code).await?;
        let own = Ctx::open(&office.db, &Store::in_memory(), "acme", &grant.token).await?;
        let shortest = leave::shorten(&own, to(&shorter, "2027-06-16")).await?;
        assert_eq!(office.ended(&shortest).await?, given, "{email}, again");
        assert_eq!(shortest.lends_nothing, given, "{email}");
    }
    Ok(())
}

/// A takeout carries a leave that waits with what was kept of it.
#[tokio::test]
async fn a_takeout_carries_what_a_waiting_leave_keeps() -> Result<()> {
    let office = office().await?;
    let ada = office.operator("ada@example.com", true).await?;
    leave::ask(&ada, asking("sick", BEN)).await?;
    let store = Store::in_memory();
    let takeout = tenant::export(&office.db, &store, "acme").await?;
    tenant::import(&office.db, &store, "copy", "Copy", &takeout).await?;
    let copy = office.db.tenant(&TenantId::parse("copy")?).await?;
    assert_eq!(kept(&copy).await?, 1);
    Ok(())
}

/// A workspace at identity schema 115 with one leave waiting and one approved,
/// each with a delegate. Nothing says whose session the first was asked in: it
/// is approved, lends nothing and says so, and its person lends by hand. The
/// second goes on as it was, shortened too.
#[tokio::test]
async fn a_leave_that_waited_through_the_upgrade_lends_nothing() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = empty(&db).await?;
    assert!(schema::apply(&handle, "identity", 115, V115).await?);
    xlarge_module_attendance::migrate(&handle).await?;
    for (email, role) in [
        ("mia@example.com", Role::Manager),
        ("ada@example.com", Role::Operator),
        ("ben@example.com", Role::Operator),
    ] {
        let user = NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some(PASSWORD.into()),
        };
        identity::create_user(&handle, user).await?;
    }
    handle
        .guarded(
            "LET $ada = (SELECT VALUE id FROM ONLY app_user WHERE email = 'ada@example.com' LIMIT 1);
             LET $ben = (SELECT VALUE id FROM ONLY app_user WHERE email = 'ben@example.com' LIMIT 1);
             CREATE approval_delegation:old SET lender = $ada, delegate = $ben,
                 starts_on = '2026-12-01', ends_on = '2098-12-31',
                 starts_at = d'2026-12-01T00:00:00Z', ends_at = d'2099-01-01T00:00:00Z',
                 reason = 'Leave';
             CREATE leave_request:approved SET person = $ada, kind = 'other', delegate = $ben,
                 from_day = '2026-12-01', to_day = '2098-12-31', days = 9999dec,
                 state = 'approved', delegation = approval_delegation:old;
             CREATE leave_request:waits SET person = $ada, kind = 'other', delegate = $ben,
                 from_day = '2099-06-15', to_day = '2099-06-19', days = 5dec;",
        )
        .run()
        .await?;

    assert!(identity::migrate(&handle).await?);
    xlarge_module_attendance::migrate(&handle).await?;
    let open = async |email: &str| -> Result<Ctx> {
        let grant = identity::sign_in(&handle, email, PASSWORD).await?;
        Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await
    };
    let (manager, ada) = (
        open("mia@example.com").await?,
        open("ada@example.com").await?,
    );

    let waits = leave::leave(&manager, "waits").await?;
    assert!(waits.lends_nothing && !waits.delegate_gone, "before it");
    let approved = leave::approve(&manager, at(&waits)).await?;
    assert_eq!(approved.row.state, "approved");
    assert_eq!(approved.row.delegation, None);
    assert!(approved.lends_nothing && !approved.delegate_gone);
    let by_hand = delegation::lend(
        &ada,
        Lending {
            delegate: "ben@example.com".into(),
            starts_on: "2099-06-15".into(),
            ends_on: "2099-06-19".into(),
            reason: "On leave".into(),
        },
    )
    .await?;
    assert_eq!(by_hand.ended_at, None);

    let old = leave::leave(&ada, "approved").await?;
    assert!(old.lends && !old.lends_nothing);
    let shorter = leave::shorten(&ada, to(&old, "2027-12-31")).await?;
    let id = shorter.row.delegation.as_deref().expect("a shorter one");
    assert!(delegation::get(&handle, id).await?.running);
    Ok(())
}
