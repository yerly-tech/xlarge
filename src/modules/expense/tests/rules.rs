//! Every rule this module promises (spec 113), with a test that tries to break
//! it: a claim new as a draft and numbered, its lines' VAT worked out from what
//! was paid, every move from the state it names and at the version read, the
//! claimant never approving it, a submitted claim's lines never changing, sent
//! back as a draft with the reason, due to the books once when approved and
//! once when paid, invisible to another workspace, and a receipt read by the
//! workspace's model into a line for its person to check.

use rust_decimal::Decimal;
use xlarge_module_expense::claims;
use xlarge_module_expense::model::{
    At, Claim, ClaimChange, ClaimFilter, LineChange, NewClaim, NewLine, Paying, Reading, Refusing,
};
use xlarge_module_expense::receipts;
use xlarge_platform::agents::provider::{Reply, Scripted};
use xlarge_platform::books::{self, Due};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str, currency: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    for module in ["expense", "tax"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::seed(&handle).await?;
    xlarge_module_expense::migrate(&handle).await?;
    xlarge_module_expense::seed(&handle).await?;
    Ok(handle)
}

struct Ready {
    db: Db,
    handle: Handle,
    manager: Ctx,
    other_manager: Ctx,
    ada: Ctx,
    ben: Ctx,
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn ready() -> Result<Ready> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<Ready> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme", currency).await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let other_manager = signed_in(&db, &handle, "acme", "max@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Staff).await?;
    Ok(Ready {
        db,
        handle,
        manager,
        other_manager,
        ada,
        ben,
    })
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

fn at(claim: &Claim) -> At {
    At {
        id: claim.listed.row.id.clone(),
        version: claim.listed.row.version,
    }
}

async fn a_claim(person: &Ctx, title: &str) -> Result<Claim> {
    claims::create(
        person,
        NewClaim {
            title: title.into(),
            period: Some("2026-10".into()),
        },
    )
    .await
}

fn a_line(claim: &Claim, day: &str, category: &str, gross: &str, vat: Option<&str>) -> NewLine {
    NewLine {
        id: claim.listed.row.id.clone(),
        day: day.into(),
        category: category.into(),
        gross: d(gross),
        vat_code: vat.map(str::to_string),
        note: None,
        file: None,
    }
}

/// A claim of three lines in two categories, ada's, submitted.
async fn submitted(ready: &Ready) -> Result<Claim> {
    let claim = a_claim(&ready.ada, "Ankara visit").await?;
    claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-10-02", "travel", "1200", Some("KDV20A")),
    )
    .await?;
    claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-10-03", "travel", "360", Some("KDV20A")),
    )
    .await?;
    let claim = claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-10-03", "meals", "550", Some("KDV10A")),
    )
    .await?;
    claims::submit(&ready.ada, at(&claim)).await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

async fn books_due(handle: &Handle) -> Result<Vec<Due>> {
    xlarge_platform::event::pending(handle)
        .await?
        .into_iter()
        .filter(|event| event.name == books::DUE)
        .map(|event| books::read(&event.payload))
        .collect()
}

// invariant 527
#[tokio::test]
async fn a_new_claim_is_a_draft_numbered_of_whoever_writes_it() -> Result<()> {
    let ready = ready().await?;
    let first = a_claim(&ready.ada, "Ankara visit").await?;
    let second = a_claim(&ready.ben, "Stationery").await?;
    assert_eq!(first.listed.row.state, "draft");
    assert!(first.draft && first.mine && !first.may_submit, "{first:?}");
    assert!(
        first.listed.row.code.starts_with("MSR-"),
        "{}",
        first.listed.row.code
    );
    assert!(first.listed.row.code.ends_with("-0001"));
    assert!(second.listed.row.code.ends_with("-0002"));
    assert_eq!(first.listed.row.email, "ada@example.com");
    assert_eq!(first.listed.row.currency, "TRY");
    // A staff member, who holds reads only, claims too: one's own is `own`.
    assert!(xlarge_platform::permission::allows(
        Role::Staff,
        "expense.own"
    ));
    assert!(!xlarge_platform::permission::allows(
        Role::Operator,
        "expense.admin"
    ));
    refused_with(
        claims::create(
            &ready.ada,
            NewClaim {
                title: "Bad month".into(),
                period: Some("2026-13".into()),
            },
        )
        .await,
        "expense.bad_period",
    );
    Ok(())
}

#[tokio::test]
async fn a_lines_vat_is_worked_out_from_what_was_paid_and_summed_by_category() -> Result<()> {
    let ready = ready().await?;
    let claim = a_claim(&ready.ada, "Ankara visit").await?;
    let claim = claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-10-02", "travel", "1200", Some("kdv20a")),
    )
    .await?;
    let line = &claim.lines[0];
    assert_eq!((line.vat, line.net), (d("200"), d("1000")));
    assert_eq!(line.vat_code.as_deref(), Some("KDV20A"));
    assert_eq!(line.account, "770");
    let claim = claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-10-03", "meals", "100", None),
    )
    .await?;
    let claim = claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-10-04", "travel", "99.99", Some("KDV20A")),
    )
    .await?;
    assert_eq!(claim.listed.row.gross, d("1399.99"));
    assert_eq!(claim.listed.row.lines, 3);
    let travel = claim
        .by_category
        .iter()
        .find(|one| one.category == "travel")
        .expect("travel");
    // 99.99 at 20 per cent carries 16.665, rounded to 16.67.
    assert_eq!((travel.gross, travel.vat), (d("1299.99"), d("216.67")));
    assert_eq!(travel.net + travel.vat, travel.gross);
    // A sale's rate is not a purchase's, and nothing is paid for nothing.
    refused_with(
        claims::add_line(
            &ready.ada,
            a_line(&claim, "2026-10-04", "travel", "10", Some("KDV20")),
        )
        .await,
        "expense.no_such_vat",
    );
    refused_with(
        claims::add_line(
            &ready.ada,
            a_line(&claim, "2026-10-04", "travel", "0", None),
        )
        .await,
        "expense.gross_positive",
    );
    refused_with(
        claims::add_line(
            &ready.ada,
            a_line(&claim, "2026-10-04", "parking", "10", None),
        )
        .await,
        "expense.no_such_category",
    );
    // Somebody else's draft is not theirs to add to.
    refused_with(
        claims::add_line(
            &ready.ben,
            a_line(&claim, "2026-10-04", "travel", "10", None),
        )
        .await,
        "expense.not_yours",
    );
    Ok(())
}

// invariant 524
// invariant 526
#[tokio::test]
async fn every_move_is_from_the_state_it_names_and_at_the_version_read() -> Result<()> {
    let ready = ready().await?;
    let empty = a_claim(&ready.ada, "Nothing yet").await?;
    refused_with(
        claims::submit(&ready.ada, at(&empty)).await,
        "expense.no_lines",
    );
    refused_with(
        claims::approve(&ready.manager, at(&empty)).await,
        "expense.not_now",
    );
    refused_with(
        claims::pay(
            &ready.manager,
            Paying {
                id: empty.listed.row.id.clone(),
                version: empty.listed.row.version,
                account: None,
                day: None,
            },
        )
        .await,
        "expense.not_now",
    );

    let claim = claims::add_line(
        &ready.ada,
        a_line(&empty, "2026-10-02", "fuel", "500", None),
    )
    .await?;
    // The version read before the line was added is not the claim's now.
    refused_with(
        claims::submit(&ready.ada, at(&empty)).await,
        "expense.stale",
    );
    let claim = claims::submit(&ready.ada, at(&claim)).await?;
    assert_eq!(claim.listed.row.state, "submitted");
    assert_eq!(claim.listed.row.asked, Some(d("500")));
    refused_with(
        claims::submit(&ready.ada, at(&claim)).await,
        "expense.not_a_draft",
    );
    refused_with(
        claims::pay(
            &ready.manager,
            Paying {
                id: claim.listed.row.id.clone(),
                version: claim.listed.row.version,
                account: None,
                day: None,
            },
        )
        .await,
        "expense.not_now",
    );
    let stale = At {
        id: claim.listed.row.id.clone(),
        version: claim.listed.row.version - 1,
    };
    refused_with(
        claims::approve(&ready.manager, stale).await,
        "expense.stale",
    );
    // The table holds the ways too: a draft never jumps to paid.
    refused_with(
        ready
            .handle
            .guarded("UPDATE type::record('expense_claim', $id) SET state = 'paid', version = version + 1;")
            .bind("id", &claim.listed.row.id)
            .run()
            .await
            .map(|_| ()),
        "expense.not_now",
    );
    Ok(())
}

// invariant 525
#[tokio::test]
async fn nobody_approves_their_own_claim_and_a_manager_asks_another() -> Result<()> {
    let ready = ready().await?;
    let claim = submitted(&ready).await?;
    // An operator may not approve at all.
    refused_with(
        claims::approve(&ready.ada, at(&claim)).await,
        "expense.not_yours",
    );
    // A manager's own claim waits for somebody else.
    let mine = a_claim(&ready.manager, "Customer dinner").await?;
    let mine = claims::add_line(
        &ready.manager,
        a_line(&mine, "2026-10-05", "meals", "800", Some("KDV10A")),
    )
    .await?;
    let mine = claims::submit(&ready.manager, at(&mine)).await?;
    assert!(!mine.may_decide, "{mine:?}");
    refused_with(
        claims::approve(&ready.manager, at(&mine)).await,
        "expense.needs_another",
    );
    refused_with(
        claims::refuse(
            &ready.manager,
            Refusing {
                id: mine.listed.row.id.clone(),
                version: mine.listed.row.version,
                reason: "Mine".into(),
            },
        )
        .await,
        "expense.needs_another",
    );
    // The table refuses it too, whoever writes it.
    refused_with(
        ready
            .handle
            .guarded(
                "UPDATE type::record('expense_claim', $id) SET state = 'approved',
                     approved_by = person, version = version + 1;",
            )
            .bind("id", &mine.listed.row.id)
            .run()
            .await
            .map(|_| ()),
        "expense.needs_another",
    );
    let approved = claims::approve(&ready.other_manager, at(&mine)).await?;
    assert_eq!(approved.listed.row.state, "approved");
    assert_eq!(
        approved.listed.row.approved_by.as_deref(),
        Some("max@example.com")
    );
    // And ada's, which is not theirs, the first manager approves.
    let other = claims::approve(&ready.manager, at(&claim)).await?;
    assert_eq!(
        other.listed.row.approved_by.as_deref(),
        Some("mia@example.com")
    );
    Ok(())
}

// invariant 496
#[tokio::test]
async fn a_submitted_claim_refuses_a_line_and_sent_back_it_is_a_draft_with_the_reason() -> Result<()>
{
    let ready = ready().await?;
    let claim = submitted(&ready).await?;
    refused_with(
        claims::add_line(
            &ready.ada,
            a_line(&claim, "2026-10-06", "office", "50", None),
        )
        .await,
        "expense.not_a_draft",
    );
    let line = claim.lines[0].id.clone();
    refused_with(
        claims::update_line(
            &ready.ada,
            LineChange {
                id: line.clone(),
                day: None,
                category: None,
                gross: Some(d("1")),
                vat_code: None,
                note: None,
                file: None,
            },
        )
        .await,
        "expense.not_a_draft",
    );
    refused_with(
        claims::remove_line(&ready.ada, &line).await,
        "expense.not_a_draft",
    );
    refused_with(
        claims::update(
            &ready.ada,
            ClaimChange {
                id: claim.listed.row.id.clone(),
                version: None,
                title: Some("Changed".into()),
                period: None,
            },
        )
        .await,
        "expense.not_a_draft",
    );
    // Nor does the table take one written past the code.
    refused_with(
        ready
            .handle
            .guarded("UPDATE type::record('expense_line', $id) SET note = 'later';")
            .bind("id", &line)
            .run()
            .await
            .map(|_| ()),
        "expense.not_a_draft",
    );

    refused_with(
        claims::refuse(
            &ready.manager,
            Refusing {
                id: claim.listed.row.id.clone(),
                version: claim.listed.row.version,
                reason: " ".into(),
            },
        )
        .await,
        "expense.reason_needed",
    );
    let back = claims::refuse(
        &ready.manager,
        Refusing {
            id: claim.listed.row.id.clone(),
            version: claim.listed.row.version,
            reason: "The hotel's receipt is missing".into(),
        },
    )
    .await?;
    assert_eq!(back.listed.row.state, "draft");
    assert_eq!(back.listed.standing, "refused");
    assert!(back.sent_back, "{back:?}");
    assert_eq!(
        back.listed.row.reason.as_deref(),
        Some("The hotel's receipt is missing")
    );
    assert_eq!(back.listed.row.asked, None);
    let told: Vec<String> = ready
        .handle
        .conn()
        .query("SELECT VALUE code FROM notification WHERE user = $user ORDER BY created_at")
        .bind(("user", ready.ada.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(told, vec!["expense.alert.refused"]);
    // As a draft again, it is put right and submitted again.
    let back = claims::add_line(
        &ready.ada,
        a_line(&back, "2026-10-02", "accommodation", "2400", Some("KDV10A")),
    )
    .await?;
    let again = claims::submit(&ready.ada, at(&back)).await?;
    assert_eq!(again.listed.row.asked, Some(d("4510")));
    assert_eq!(again.listed.standing, "submitted");
    Ok(())
}

/// A claim written in company B is due to B's books while the approver is
/// working in company A (spec 189). Paying it posts into the same books.
#[tokio::test]
async fn a_claim_of_company_b_posts_into_bs_books_while_working_in_a() -> Result<()> {
    let ready = ready().await?;
    let grant =
        identity::sign_in(&ready.handle, "ada@example.com", "a long enough password").await?;
    let token = grant.token;
    let home = Ctx::open(&ready.db, &Store::in_memory(), "acme", &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &ready.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::add_company_member(&ready.handle, "the", ready.manager.actor()).await?;
    identity::add_company_member(&ready.handle, "south", ready.manager.actor()).await?;

    identity::set_current_company(&ready.handle, &session, &user, "south").await?;
    let south = Ctx::open(&ready.db, &Store::in_memory(), "acme", &token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let claim = a_claim(&south, "Ankara visit").await?;
    assert_eq!(claim.listed.row.company, "south");
    let claim = claims::add_line(
        &south,
        a_line(&claim, "2026-10-02", "travel", "1200", Some("KDV20A")),
    )
    .await?;
    let claim = claims::submit(&south, at(&claim)).await?;

    let manager_grant =
        identity::sign_in(&ready.handle, "mia@example.com", "a long enough password").await?;
    let manager_home =
        Ctx::open(&ready.db, &Store::in_memory(), "acme", &manager_grant.token).await?;
    let manager_session = manager_home.principal().session.clone().expect("a session");
    identity::set_current_company(
        &ready.handle,
        &manager_session,
        ready.manager.actor(),
        "the",
    )
    .await?;
    let manager = Ctx::open(&ready.db, &Store::in_memory(), "acme", &manager_grant.token).await?;
    assert_eq!(manager.current_company().as_deref(), Some("the"));
    let approved = claims::approve(&manager, at(&claim)).await?;
    assert_eq!(approved.listed.row.company, "south");
    let paid = claims::pay(
        &manager,
        Paying {
            id: claim.listed.row.id.clone(),
            version: approved.listed.row.version,
            account: None,
            day: Some("2026-10-20".into()),
        },
    )
    .await?;
    assert_eq!(paid.listed.row.company, "south");
    let due = books_due(&ready.handle).await?;
    assert!(!due.is_empty());
    assert!(
        due.iter()
            .all(|one| one.company.as_deref() == Some("south")),
        "{due:?}"
    );
    Ok(())
}

/// A claim waits for the managers of its own company, whichever others whoever
/// wrote it is in; a company with none of its own leaves it to the owner.
#[tokio::test]
async fn a_claim_is_told_to_the_managers_of_its_own_company() -> Result<()> {
    let ready = ready().await?;
    let grant =
        identity::sign_in(&ready.handle, "ada@example.com", "a long enough password").await?;
    let home = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &ready.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    for manager in [&ready.manager, &ready.other_manager] {
        identity::add_company_member(&ready.handle, "the", manager.actor()).await?;
    }
    identity::set_current_company(&ready.handle, &session, &user, "south").await?;
    let south = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;
    let sent = async |title: &str| -> Result<Vec<serde_json::Value>> {
        let claim = a_claim(&south, title).await?;
        let line = a_line(&claim, "2026-10-02", "travel", "1200", Some("KDV20A"));
        let claim = claims::add_line(&south, line).await?;
        claims::submit(&south, at(&claim)).await?;
        let mut found = ready
            .handle
            .conn()
            .query(
                "SELECT VALUE user ?? role FROM notification
                 WHERE code = 'expense.alert.submitted' AND params.title = $title",
            )
            .bind(("title", title.to_string()))
            .await?;
        Ok(found.take(0)?)
    };
    assert_eq!(sent("Nobody there").await?, ["owner"]);

    let lee = identity::create_user(
        &ready.handle,
        NewUser {
            email: "lee@south.example".into(),
            name: "Lee".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&ready.handle, "south", &lee.id).await?;
    assert_eq!(sent("Lee is").await?, [lee.id.as_str()]);
    Ok(())
}

/// Nobody approves their own claim, so whoever wrote it is left out before
/// anybody is counted: where nobody else of its company may approve it, the
/// owner hears of it, and an owner's own goes to another owner.
#[tokio::test]
async fn a_manager_s_own_claim_reaches_somebody_who_may_approve_it() -> Result<()> {
    let ready = ready().await?;
    let owner = signed_in(
        &ready.db,
        &ready.handle,
        "acme",
        "olive@example.com",
        Role::Owner,
    )
    .await?;
    let grant =
        identity::sign_in(&ready.handle, "mia@example.com", "a long enough password").await?;
    let mia = ready.manager.actor();
    let home = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &ready.handle,
        Some(&session),
        mia,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::add_company_member(&ready.handle, "the", owner.actor()).await?;
    identity::set_current_company(&ready.handle, &session, mia, "south").await?;
    let south = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;
    let sent = async |person: &Ctx, title: &str| -> Result<Vec<String>> {
        let claim = a_claim(person, title).await?;
        assert_eq!(claim.listed.row.company, "south");
        let line = a_line(&claim, "2026-10-02", "travel", "1200", Some("KDV20A"));
        let claim = claims::add_line(person, line).await?;
        claims::submit(person, at(&claim)).await?;
        let mut found = ready
            .handle
            .conn()
            .query(
                "SELECT VALUE user ?? role FROM notification
                 WHERE code = 'expense.alert.submitted' AND params.title = $title",
            )
            .bind(("title", title.to_string()))
            .await?;
        Ok(found.take(0)?)
    };
    let olive = async || {
        let grant =
            identity::sign_in(&ready.handle, "olive@example.com", "a long enough password").await?;
        Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await
    };
    assert_eq!(sent(&south, "Mia alone").await?, ["owner"]);
    let reads = olive().await?;
    let bell = xlarge_platform::notify::unread(reads.handle(), reads.actor(), Role::Owner).await?;
    assert_eq!(bell.len(), 1, "she is not in South, and hears: {bell:?}");

    // An owner of South is somebody left to tell; their own claim is not
    // theirs to approve, and goes to the other owner.
    identity::add_company_member(&ready.handle, "south", owner.actor()).await?;
    assert_eq!(sent(&south, "Olive too").await?, [owner.actor()]);
    let other = signed_in(
        &ready.db,
        &ready.handle,
        "acme",
        "oscar@example.com",
        Role::Owner,
    )
    .await?;
    identity::add_company_member(&ready.handle, "the", other.actor()).await?;
    ready
        .handle
        .conn()
        .query("DELETE company_member WHERE company = company:south AND user.email = 'mia@example.com'")
        .await?
        .check()?;
    let grant =
        identity::sign_in(&ready.handle, "olive@example.com", "a long enough password").await?;
    let session = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token)
        .await?
        .principal()
        .session
        .clone()
        .expect("a session");
    identity::set_current_company(&ready.handle, &session, owner.actor(), "south").await?;
    let olive = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(sent(&olive, "Olive's own").await?, [other.actor()]);
    Ok(())
}

/// Each company numbers its own claims (spec 189). The first company keeps
/// the series already printed. Another company starts at one, so both may
/// carry MSR-…-0001. The same code twice in one company is refused.
#[tokio::test]
async fn each_company_numbers_its_own_claims() -> Result<()> {
    let ready = ready().await?;
    let home = a_claim(&ready.ada, "Ankara visit").await?;
    assert!(
        home.listed.row.code.ends_with("-0001"),
        "{}",
        home.listed.row.code
    );

    let grant =
        identity::sign_in(&ready.handle, "ada@example.com", "a long enough password").await?;
    let token = grant.token;
    let opened = Ctx::open(&ready.db, &Store::in_memory(), "acme", &token).await?;
    let user = opened.principal().user.clone();
    let session = opened.principal().session.clone().expect("a session");
    identity::add_company(
        &ready.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&ready.handle, &session, &user, "south").await?;
    let south = Ctx::open(&ready.db, &Store::in_memory(), "acme", &token).await?;
    let there = a_claim(&south, "Izmir visit").await?;
    assert_eq!(there.listed.row.company, "south");
    assert_eq!(there.listed.row.code, home.listed.row.code);

    let again = ready
        .handle
        .guarded(
            "CREATE expense_claim SET code = $code, title = 'Again',
                 company = type::record('company', 'south'),
                 period = '2026-10', currency = 'TRY',
                 person = type::record('app_user', $me);",
        )
        .bind("code", there.listed.row.code.clone())
        .bind("me", south.actor().to_string())
        .run()
        .await;
    match again {
        Err(err) => assert_eq!(err.code, "db.duplicate", "{err:?}"),
        Ok(_) => panic!("the same code twice in one company"),
    }

    let second = a_claim(&south, "Second").await?;
    assert!(
        second.listed.row.code.ends_with("-0002"),
        "{}",
        second.listed.row.code
    );
    let home_again = a_claim(&ready.ada, "Stationery").await?;
    assert!(
        home_again.listed.row.code.ends_with("-0002"),
        "{}",
        home_again.listed.row.code
    );
    Ok(())
}

// invariant 479
// invariant 559
// invariant 478
#[tokio::test]
async fn approved_it_is_due_to_the_books_by_category_and_paid_it_clears_what_was_owed() -> Result<()>
{
    let ready = ready().await?;
    let claim = submitted(&ready).await?;
    assert!(books_due(&ready.handle).await?.is_empty());
    let approved = claims::approve(&ready.manager, at(&claim)).await?;
    let mut due = books_due(&ready.handle).await?;
    due.sort_by(|a, b| a.document.cmp(&b.document));
    assert_eq!(due.len(), 2, "one entry a category: {due:?}");
    let id = &claim.listed.row.id;
    assert_eq!(due[0].document, format!("expense:{id}:meals"));
    assert_eq!(due[1].document, format!("expense:{id}:travel"));
    for one in &due {
        assert_eq!(one.kind, books::kind::EXPENSE_CLAIM);
        assert_eq!(one.reference, claim.listed.row.code);
        assert_eq!(one.account.as_deref(), Some("770"));
        assert_eq!(one.partner, None);
    }
    assert_eq!((due[0].amount, due[0].vat), (d("550"), d("50")));
    assert_eq!((due[1].amount, due[1].vat), (d("1560"), d("260")));
    // Approved once: approving again posts nothing more.
    refused_with(
        claims::approve(&ready.other_manager, at(&claim)).await,
        "expense.stale",
    );
    refused_with(
        claims::approve(&ready.other_manager, at(&approved)).await,
        "expense.not_now",
    );
    assert_eq!(books_due(&ready.handle).await?.len(), 2);

    refused_with(
        claims::pay(
            &ready.manager,
            Paying {
                id: id.clone(),
                version: approved.listed.row.version,
                account: Some("bank".into()),
                day: None,
            },
        )
        .await,
        "expense.bad_account",
    );
    let paid = claims::pay(
        &ready.manager,
        Paying {
            id: id.clone(),
            version: approved.listed.row.version,
            account: None,
            day: Some("2026-10-20".into()),
        },
    )
    .await?;
    assert_eq!(paid.listed.row.state, "paid");
    assert_eq!(paid.listed.row.paid_from.as_deref(), Some("102"));
    let due = books_due(&ready.handle).await?;
    let payment: Vec<&Due> = due
        .iter()
        .filter(|one| one.kind == books::kind::EXPENSE_PAID)
        .collect();
    assert_eq!(payment.len(), 1, "{due:?}");
    assert_eq!(payment[0].document, format!("expense_paid:{id}"));
    assert_eq!(payment[0].amount, d("2110"));
    assert_eq!(payment[0].day, "2026-10-20");
    assert_eq!(payment[0].account.as_deref(), Some("102"));
    // Paid once.
    refused_with(
        claims::pay(
            &ready.manager,
            Paying {
                id: id.clone(),
                version: paid.listed.row.version,
                account: None,
                day: None,
            },
        )
        .await,
        "expense.not_now",
    );
    assert_eq!(books_due(&ready.handle).await?.len(), 3);
    // A category sent to another account posts there from then on.
    let fuel = xlarge_module_expense::categories::get(&ready.handle, "fuel").await?;
    let fuel = xlarge_module_expense::categories::update(
        &ready.handle,
        xlarge_module_expense::model::CategoryChange {
            id: fuel.id,
            version: Some(fuel.version),
            name: None,
            account: Some("770.01".into()),
            reinvoice_product: None,
        },
    )
    .await?;
    assert_eq!(fuel.account, "770.01");
    Ok(())
}

/// Approving posts the category's account as it is then. Renaming that
/// account afterwards changes the category, and the claim still shows the
/// account the books were given.
#[tokio::test]
async fn an_approved_line_keeps_the_account_it_was_posted_to() -> Result<()> {
    let ready = ready().await?;
    let claim = submitted(&ready).await?;
    let approved = claims::approve(&ready.manager, at(&claim)).await?;
    assert!(
        approved
            .lines
            .iter()
            .any(|line| line.category == "travel" && line.account == "770"),
        "{:?}",
        approved.lines
    );
    let travel = xlarge_module_expense::categories::get(&ready.handle, "travel").await?;
    xlarge_module_expense::categories::update(
        &ready.handle,
        xlarge_module_expense::model::CategoryChange {
            id: travel.id,
            version: Some(travel.version),
            name: None,
            account: Some("770.01".into()),
            reinvoice_product: None,
        },
    )
    .await?;
    let shown = claims::claim(&ready.manager, &claim.listed.row.id).await?;
    let travel_lines: Vec<_> = shown
        .lines
        .iter()
        .filter(|line| line.category == "travel")
        .collect();
    assert!(!travel_lines.is_empty());
    assert!(
        travel_lines.iter().all(|line| line.account == "770"),
        "the screen followed the category: {travel_lines:?}"
    );
    Ok(())
}

// invariant 545
#[tokio::test]
async fn one_workspaces_claims_are_another_workspaces_never() -> Result<()> {
    let ready = ready().await?;
    let claim = submitted(&ready).await?;
    let other = workspace(&ready.db, "globex", "TRY").await?;
    let stranger = signed_in(&ready.db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        claims::claim(&stranger, &claim.listed.row.id).await,
        "expense.no_such_claim",
    );
    let everybody = claims::list(
        &stranger,
        ClaimFilter {
            whose: Some("all".into()),
            ..ClaimFilter::default()
        },
    )
    .await?;
    assert!(everybody.rows.is_empty());
    refused_with(
        claims::approve(&stranger, at(&claim)).await,
        "expense.no_such_claim",
    );
    // And inside one workspace, a person sees their own; a manager anybody's.
    refused_with(
        claims::claim(&ready.ben, &claim.listed.row.id).await,
        "expense.not_yours",
    );
    let mine = claims::list(&ready.ben, ClaimFilter::default()).await?;
    assert!(mine.rows.is_empty());
    let all = claims::list(
        &ready.manager,
        ClaimFilter {
            whose: Some("all".into()),
            state: Some("submitted".into()),
            ..ClaimFilter::default()
        },
    )
    .await?;
    assert_eq!(all.rows.len(), 1);
    Ok(())
}

/// A picture of one pixel, which is all a script needs to be sent.
const PIXEL: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

#[tokio::test]
async fn a_receipt_is_read_by_the_workspaces_model_into_a_line_to_check() -> Result<()> {
    let ready = ready().await?;
    let claim = a_claim(&ready.ada, "Ankara visit").await?;
    // No model, no button.
    assert!(!claim.may_read);
    ready
        .handle
        .guarded(
            "CREATE type::record('agent_model', 'the') SET place = 'local', shape = 'openai',
                 endpoint = 'in-the-building', model = 'qwen';",
        )
        .run()
        .await?;
    let claim = claims::claim(&ready.ada, &claim.listed.row.id).await?;
    assert!(claim.may_read);

    let picture = xlarge_platform::files::attach(
        &ready.handle,
        ready.ada.files(),
        ready.ada.tenant(),
        ready.ada.actor(),
        NewAttachment {
            name: "receipt.png",
            content_type: "image/png",
            bytes: PIXEL.to_vec(),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    let model = Scripted::new(vec![Reply::saying(
        "```json\n{\"day\": \"2026-10-03\", \"gross\": \"240.00\", \"vatRate\": 20}\n```",
    )]);
    let read = receipts::read_with(
        &ready.ada,
        &model,
        Reading {
            id: claim.listed.row.id.clone(),
            file: picture.id.clone(),
        },
    )
    .await?;
    let line = &read.lines[0];
    assert_eq!(line.day, "2026-10-03");
    assert_eq!(line.gross, d("240.00"));
    assert_eq!(line.vat_code.as_deref(), Some("KDV20A"));
    assert_eq!((line.vat, line.net), (d("40"), d("200")));
    assert_eq!(line.category, "other");
    assert!(line.read, "marked as read, for the person to check");
    assert_eq!(line.file.as_deref(), Some(picture.id.as_str()));
    // What the model was sent: the picture's type and size, never its bytes in
    // what a script keeps.
    let sent = model.sent();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].contains("\"media_type\":\"image/png\""),
        "{}",
        sent[0]
    );
    assert!(
        !sent[0].contains("iVBOR"),
        "the bytes are never kept: {}",
        sent[0]
    );

    // Checked and put right by its person, it is no longer marked.
    let checked = claims::update_line(
        &ready.ada,
        LineChange {
            id: line.id.clone(),
            day: None,
            category: Some("meals".into()),
            gross: None,
            vat_code: Some("KDV10A".into()),
            note: Some("Lunch with the customer".into()),
            file: None,
        },
    )
    .await?;
    assert!(!checked.row.read);
    assert_eq!(
        (checked.row.vat, checked.row.net),
        (d("21.82"), d("218.18"))
    );
    assert!(checked.has_file);

    // A receipt the model finds no amount on is left unread, and a PDF is not
    // a picture.
    let unread = Scripted::new(vec![Reply::saying("I cannot read this receipt.")]);
    refused_with(
        receipts::read_with(
            &ready.ada,
            &unread,
            Reading {
                id: claim.listed.row.id.clone(),
                file: picture.id.clone(),
            },
        )
        .await,
        "expense.receipt_unread",
    );
    let pdf = xlarge_platform::files::attach(
        &ready.handle,
        ready.ada.files(),
        ready.ada.tenant(),
        ready.ada.actor(),
        NewAttachment {
            name: "receipt.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.4\n%%EOF\n".to_vec(),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    refused_with(
        receipts::read_with(
            &ready.ada,
            &Scripted::new(vec![]),
            Reading {
                id: claim.listed.row.id.clone(),
                file: pdf.id.clone(),
            },
        )
        .await,
        "expense.receipt_not_a_picture",
    );
    Ok(())
}

/// The company's model is not sent a receipt's picture (spec 148). The guard
/// test `a_card_inside_an_exempted_picture_span_is_refused` asked it to see a
/// card inside an exempted encoding. The rule is simpler, and it lives here:
/// with no model of the workspace's own, reading is refused before any
/// picture is encoded. The workspace's own model still reads one, through
/// `read_with` above; registering one opens this gate and does not call the
/// company model.
#[tokio::test]
async fn a_receipt_picture_is_refused_without_the_workspaces_own_model() -> Result<()> {
    let ready = ready().await?;
    let claim = a_claim(&ready.ada, "Ankara visit").await?;
    let reading = Reading {
        id: claim.listed.row.id.clone(),
        file: "no-such-file".into(),
    };
    refused_with(
        receipts::read(&ready.ada, reading.clone()).await,
        "expense.receipt_own_model",
    );

    // The workspace's own model opens the gate. An endpoint this server does
    // not offer fails closed before a picture is read or a provider is asked,
    // and the refusal is not the company's.
    ready
        .handle
        .guarded(
            "CREATE type::record('agent_model', 'the') SET place = 'local', shape = 'openai',
                 endpoint = 'not-offered', model = 'qwen';",
        )
        .run()
        .await?;
    refused_with(
        receipts::read(&ready.ada, reading).await,
        "agents.no_such_local_model",
    );
    Ok(())
}

/// A line whose claim sits outside this session is the same answer as a line
/// that is not there. Reading, changing, removing or downloading it must not
/// say the row exists, and must not use the line.
#[tokio::test]
async fn a_line_outside_the_session_reads_as_no_such_line() -> Result<()> {
    let ready = ready().await?;
    let claim = a_claim(&ready.ada, "Ankara visit").await?;
    let mut line = a_line(&claim, "2026-10-02", "travel", "1200", Some("KDV20A"));
    line.note = Some("taxi".into());
    let claim = claims::add_line(&ready.ada, line).await?;
    let line_id = claim.lines[0].id.clone();

    let session = ready.ada.principal().session.clone().expect("a session");
    identity::add_company(
        &ready.handle,
        Some(&session),
        ready.ada.actor(),
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let lee = identity::create_user(
        &ready.handle,
        NewUser {
            email: "lee@south.example".into(),
            name: "Lee".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&ready.handle, "south", &lee.id).await?;
    let grant =
        identity::sign_in(&ready.handle, "lee@south.example", "a long enough password").await?;
    let south = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;

    refused_with(claims::line(&south, &line_id).await, "expense.no_such_line");
    refused_with(
        claims::receipt_of(&south, &line_id).await,
        "expense.no_such_line",
    );
    refused_with(
        claims::update_line(
            &south,
            LineChange {
                id: line_id.clone(),
                day: None,
                category: None,
                gross: Some(d("1")),
                vat_code: None,
                note: Some("changed".into()),
                file: None,
            },
        )
        .await,
        "expense.no_such_line",
    );
    refused_with(
        claims::remove_line(&south, &line_id).await,
        "expense.no_such_line",
    );

    let kept = claims::line(&ready.ada, &line_id).await?;
    assert_eq!(kept.row.note.as_deref(), Some("taxi"));
    assert_eq!(kept.row.gross, d("1200"));
    Ok(())
}

/// VAT follows the claim even if the workspace currency changes.
async fn vat_currency_places(currency: &str, net: &str, vat: &str, changed: &str) -> Result<()> {
    let ready = ready_in(currency).await?;
    let claim = a_claim(&ready.ada, "Visit").await?;
    assert_eq!(claim.listed.row.currency, currency);
    ready
        .db
        .platform()
        .await?
        .conn()
        .query("UPDATE tenant:acme SET base_currency = 'TRY', version += 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let claim = claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-10-02", "travel", "1000", Some("KDV20A")),
    )
    .await?;
    assert_eq!(claim.lines[0].net, d(net), "{currency}");
    assert_eq!(claim.lines[0].vat, d(vat), "{currency}");
    let line = claims::update_line(
        &ready.ada,
        LineChange {
            id: claim.lines[0].id.clone(),
            day: None,
            category: None,
            gross: Some(d("500")),
            vat_code: None,
            note: None,
            file: None,
        },
    )
    .await?;
    assert_eq!(line.row.vat, d(changed), "{currency}");
    Ok(())
}

#[tokio::test]
async fn vat_currency_places_jpy() -> Result<()> {
    vat_currency_places("JPY", "833", "167", "83").await
}

#[tokio::test]
async fn vat_currency_places_kwd() -> Result<()> {
    vat_currency_places("KWD", "833.333", "166.667", "83.333").await
}

#[tokio::test]
async fn vat_currency_places_try() -> Result<()> {
    vat_currency_places("TRY", "833.33", "166.67", "83.33").await
}

#[tokio::test]
async fn late_documents_date_claims_by_month() -> Result<()> {
    let world = ready().await?;
    world
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T21:30:00Z").expect("instant"));
    a_claim(&world.ada, "Travel").await?;
    let late = claims::create(
        &world.ada,
        NewClaim {
            title: "December".into(),
            period: Some("2025-12".into()),
        },
    )
    .await?;
    assert_eq!(late.listed.row.code, "MSR-2025-0001");
    Ok(())
}

#[tokio::test]
async fn year_turn_claim_and_vat_follow_the_open_month() -> Result<()> {
    let ready = ready().await?;
    ready.db.set_clock(
        xlarge_platform::clock::Clock::fixed("2027-01-05T09:00:00Z").expect("test input"),
    );
    for (title, day) in [("Open", "2026-12-31"), ("Closed", "2027-01-05")] {
        let claim = claims::create(
            &ready.ada,
            NewClaim {
                title: title.into(),
                period: Some("2026-12".into()),
            },
        )
        .await?;
        let claim = claims::add_line(
            &ready.ada,
            a_line(&claim, "2026-12-20", "travel", "120", Some("KDV20A")),
        )
        .await?;
        let claim = claims::submit(&ready.ada, at(&claim)).await?;
        let approved = claims::approve(&ready.manager, at(&claim)).await?;
        let due = books_due(&ready.handle)
            .await?
            .into_iter()
            .find(|one| one.reference == approved.listed.row.code)
            .expect("test input");
        assert_eq!((due.day.as_str(), due.vat), (day, d("20")));
        assert_eq!(approved.listed.row.posted_on.as_deref(), Some(day));
        assert_eq!(
            approved.listed.row.approved_on.as_deref(),
            Some("2027-01-05")
        );
        if title == "Open" {
            ready
                .handle
                .conn()
                .query("CREATE type::record('fiscal_period','2026-12') SET state='closed'")
                .await?
                .check()?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_approval_never_posts_in_the_future() -> Result<()> {
    let ready = ready().await?;
    ready
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2027-01-10T09:00:00Z").expect("fixed"));
    let claim = claims::create(
        &ready.ada,
        NewClaim {
            title: "January".into(),
            period: Some("2027-01".into()),
        },
    )
    .await?;
    let claim = claims::add_line(
        &ready.ada,
        a_line(&claim, "2027-01-08", "travel", "120", Some("KDV20A")),
    )
    .await?;
    let claim = claims::submit(&ready.ada, at(&claim)).await?;
    let approved = claims::approve(&ready.manager, at(&claim)).await?;
    assert_eq!(approved.listed.row.posted_on.as_deref(), Some("2027-01-10"));
    let due = books_due(&ready.handle).await?;
    assert_eq!((due[0].day.as_str(), due[0].vat), ("2027-01-10", d("20")));
    Ok(())
}

#[tokio::test]
async fn year_turn_claim_keeps_three_places() -> Result<()> {
    let ready = ready_in("KWD").await?;
    ready
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2027-01-05T09:00:00Z").expect("fixed"));
    let claim = claims::create(
        &ready.ada,
        NewClaim {
            title: "Travel".into(),
            period: Some("2026-12".into()),
        },
    )
    .await?;
    let claim = claims::add_line(
        &ready.ada,
        a_line(&claim, "2026-12-20", "travel", "1000", Some("KDV20A")),
    )
    .await?;
    let claim = claims::submit(&ready.ada, at(&claim)).await?;
    let approved = claims::approve(&ready.manager, at(&claim)).await?;
    assert_eq!(approved.listed.row.currency, "KWD");
    let due = books_due(&ready.handle).await?;
    assert_eq!(due.len(), 1);
    assert_eq!(
        (due[0].day.as_str(), due[0].amount, due[0].vat),
        ("2026-12-31", d("1000"), d("166.667"))
    );
    Ok(())
}
