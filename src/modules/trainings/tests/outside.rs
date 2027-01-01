//! A published course on the site (spec 179, gap B27). An outside learner
//! signs up with an e-mail and is not enrolled. Progress is kept. A free
//! course opens at once. A priced course opens when Demo is done, a transfer
//! is chosen, or iyzico reports the payment done.

use std::sync::LazyLock;

use xlarge_module_payment::engine::{self, Step};
use xlarge_module_payment::model::{NoticeIn, Save};
use xlarge_module_payment::port::Door;
use xlarge_module_payment::settings;
use xlarge_module_trainings::learning;
use xlarge_module_trainings::model::{LessonSave, NewCourse, QuestionSave};
use xlarge_module_trainings::outside::{self, OutsideOffer, PayAsk};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::Egress;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::iyzico::fake::Fake;
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant::{self, NewTenant};

const TRY_IBAN: &str = "TR330006100519786457841326";
const CALLBACK: &str = "https://pay.example.test/learn";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

struct StandIn {
    egress: Egress,
}

impl Door for StandIn {
    fn egress(&self) -> Egress {
        self.egress.clone()
    }
}

fn trial() -> Draft {
    Draft {
        plan: "standart".into(),
        paid_until: None,
        kept_app: None,
        grandfathered: false,
        trial_started: Some("2026-01-01".into()),
        trial_ends: Some("2099-01-01".into()),
        language: Some("en".into()),
        readonly_until: None,
        warned_23: false,
        warned_28: false,
    }
}

fn payer() -> xlarge_module_payment::published::Payer {
    let buyer = Fake::buyer();
    xlarge_module_payment::published::Payer {
        id: buyer.id,
        name: buyer.name,
        surname: buyer.surname,
        email: buyer.email,
        identity_number: buyer.identity_number,
        address: buyer.address,
        city: buyer.city,
        country: buyer.country,
        zip: buyer.zip,
        ip: buyer.ip,
    }
}

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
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
    for module in ["trainings", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_trainings::migrate(&handle).await?;
    xlarge_module_trainings::seed(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn drafted(ctx: &Ctx) -> Result<(String, String)> {
    let rows = learning::draft(
        ctx,
        NewCourse {
            code: "fire-1".into(),
            title: "Fire safety".into(),
            summary: Some("How to leave".into()),
            training: None,
            method: None,
            iso: None,
            pass_mark: Some(80),
        },
    )
    .await?;
    let course = rows
        .into_iter()
        .find(|row| row.code == "FIRE-1")
        .expect("the course");
    learning::save_lesson(
        ctx,
        LessonSave {
            course: course.id.clone(),
            id: None,
            title: "Leave the building".into(),
            kind: "text".into(),
            body: Some("Walk to the door.".into()),
            file: None,
        },
    )
    .await?;
    for n in 1..=5 {
        learning::save_question(
            ctx,
            QuestionSave {
                course: course.id.clone(),
                id: None,
                prompt: format!("Question {n}"),
                choices: "Yes\nNo".into(),
                correct: 0,
            },
        )
        .await?;
    }
    Ok((course.id, course.draft))
}

async fn lesson_of(handle: &Handle, revision: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM lesson
             WHERE revision = type::record('course_revision', $revision)",
        )
        .bind(("revision", revision.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(ids.into_iter().next().expect("a lesson"))
}

async fn ids(handle: &Handle, table: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::table($table)")
        .bind(("table", table.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn ask(provider: &str, payer: Option<xlarge_module_payment::published::Payer>) -> PayAsk {
    PayAsk {
        provider: provider.into(),
        payer,
        callback: Some(CALLBACK.into()),
    }
}

#[test]
fn the_cookie_is_a_secret_not_the_learner_id() {
    let id = xlarge_platform::ids::new_id();
    let header = format!("theme=paper; xl_learn={id}; SameSite=Lax");
    assert!(
        outside::learner_from(&header).is_none(),
        "a record id is not a session"
    );
    let secret = "ab".repeat(32);
    let header = format!("xl_learn={secret}");
    assert_eq!(
        outside::learner_from(&header).as_deref(),
        Some(secret.as_str())
    );
    assert!(outside::learner_from("session=secret").is_none());
    let set = outside::learn_cookie(&secret);
    assert!(set.contains("Secure"));
    assert!(set.contains(&format!(
        "Max-Age={}",
        xlarge_platform::identity::SESSION_DAYS * 24 * 60 * 60
    )));
    assert!(!set.contains(&id));
    assert!(outside::clear_learn_cookie().contains("Max-Age=0"));
}

#[tokio::test]
async fn an_outside_session_is_a_secret_and_it_expires() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "learn").await?;
    let mia = signed_in(&db, &handle, "learn", "mia@example.com", Role::Manager).await?;
    let ada = outside::sign_up(&mia, "ada@example.com").await?;
    let secret = outside::issue_session(&mia, &ada.id).await?;
    assert_ne!(secret, ada.id);
    let cookie = format!("theme=paper; xl_learn={secret}");
    let found = outside::learner_from(&cookie).expect("the secret");
    assert_eq!(
        outside::learner_id(&handle, &found).await?.as_deref(),
        Some(ada.id.as_str())
    );
    assert!(
        outside::learner_id(&handle, &ada.id).await?.is_none(),
        "the record id is not a bearer"
    );
    let set = outside::learn_cookie(&secret);
    assert!(set.contains("Secure"));
    assert!(!set.contains(&ada.id));
    let again = outside::issue_session(&mia, &ada.id).await?;
    assert!(outside::learner_id(&handle, &secret).await?.is_none());
    assert_eq!(
        outside::learner_id(&handle, &again).await?.as_deref(),
        Some(ada.id.as_str())
    );
    handle
        .conn()
        .query(
            "UPDATE type::record('course_learner_session', $learner)
                 SET expires_at = <datetime> '2000-01-01T00:00:00Z'",
        )
        .bind(("learner", ada.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(outside::learner_id(&handle, &again).await?.is_none());
    let mut response = handle
        .conn()
        .query("SELECT VALUE secret_hash FROM type::record('course_learner_session', $learner)")
        .bind(("learner", ada.id))
        .await
        .map_err(AppError::from)?;
    let hashes: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    let hash = hashes.into_iter().next().flatten().expect("a digest");
    assert_eq!(hash, identity::digest_of(&again));
    assert_ne!(hash, again);
    Ok(())
}

/// A code proves its own address, once, within its tries and its minutes.
#[tokio::test]
async fn a_mailed_code_proves_its_address_once_and_five_wrong_ones_spend_it() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "learn").await?;
    let system = Ctx::system(&db, &Store::in_memory(), "learn").await?;

    // A new learner is made by the code, with the name they gave.
    let sent = outside::request_code(&system, "Ada@Example.com", Some("Ada"))
        .await?
        .expect("a code");
    assert_eq!(sent.email, "Ada@Example.com");
    assert!(ids(&handle, "course_learner").await?.is_empty());
    let other = outside::prove(&system, "eve@example.com", &sent.code, None)
        .await
        .expect_err("somebody else's code");
    assert_eq!(other.code, "trainings.outside.wrong_code");
    let (ada, secret) = outside::prove(&system, "ada@example.com", &sent.code, Some("Ada")).await?;
    assert_eq!(ada.name.as_deref(), Some("Ada"));
    assert_eq!(
        outside::learner_id(&handle, &secret).await?.as_deref(),
        Some(ada.id.as_str())
    );
    let again = outside::prove(&system, "ada@example.com", &sent.code, None)
        .await
        .expect_err("a code is spent once");
    assert_eq!(again.code, "trainings.outside.wrong_code");

    // Five wrong ones, and the right one opens nothing.
    let sent = outside::request_code(&system, "ada@example.com", None)
        .await?
        .expect("a code");
    for _ in 0..identity::MAX_CODE_ATTEMPTS {
        let wrong = outside::prove(&system, "ada@example.com", "no", None)
            .await
            .expect_err("a wrong code");
        assert_eq!(wrong.code, "trainings.outside.wrong_code");
    }
    let late = outside::prove(&system, "ada@example.com", &sent.code, None)
        .await
        .expect_err("five wrong ones spend it");
    assert_eq!(late.code, "trainings.outside.wrong_code");

    // Past its minutes it opens nothing either.
    let sent = outside::request_code(&system, "ada@example.com", None)
        .await?
        .expect("a code");
    handle
        .conn()
        .query("UPDATE course_learner_code SET expires_at = <datetime> '2000-01-01T00:00:00Z'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let late = outside::prove(&system, "ada@example.com", &sent.code, None)
        .await
        .expect_err("an expired code");
    assert_eq!(late.code, "trainings.outside.wrong_code");
    assert!(
        outside::learner_id(&handle, &secret).await?.is_some(),
        "a refused code ended her session"
    );
    Ok(())
}

#[tokio::test]
async fn a_code_spent_before_schema_9_stays_spent_after_migration() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "learn").await?;
    let system = Ctx::system(&db, &Store::in_memory(), "learn").await?;
    let spent = outside::request_code(&system, "ada@example.com", None)
        .await?
        .expect("a code");

    // Before schema 9 a successful first try left the marked row in place.
    handle
        .conn()
        .query(
            "DEFINE FIELD used_at ON course_learner_code TYPE option<datetime>;
             UPDATE course_learner_code SET attempts = 1, used_at = time::now();
             UPDATE _schema_version:trainings SET version = 8, fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let live = outside::request_code(&system, "eve@example.com", None)
        .await?
        .expect("a code");

    assert!(xlarge_module_trainings::migrate(&handle).await?);
    let refused = outside::prove(&system, &spent.email, &spent.code, None)
        .await
        .expect_err("a code spent before the upgrade");
    assert_eq!(refused.code, "trainings.outside.wrong_code");

    let remaining = ids(&handle, "course_learner_code").await?;
    assert_eq!(remaining.len(), 1);
    assert!(!xlarge_module_trainings::migrate(&handle).await?);
    assert_eq!(ids(&handle, "course_learner_code").await?, remaining);
    outside::prove(&system, &live.email, &live.code, None).await?;
    Ok(())
}

/// Two addresses that fold to one key are one learner and may be two
/// mailboxes. The code goes to the learner's own.
#[tokio::test]
async fn a_look_alike_address_is_not_mailed_the_learner_s_code() -> Result<()> {
    let db = Db::in_memory().await?;
    workspace(&db, "learn").await?;
    let system = Ctx::system(&db, &Store::in_memory(), "learn").await?;
    // Asked before the learner signs up: the code proves only the look-alike.
    let early = outside::request_code(&system, "al\u{131}@example.com", None)
        .await?
        .expect("a code");
    assert_eq!(early.email, "al\u{131}@example.com");
    outside::sign_up(&system, "ali@example.com").await?;
    let refused = outside::prove(&system, "al\u{131}@example.com", &early.code, None)
        .await
        .expect_err("another mailbox's code");
    assert_eq!(refused.code, "trainings.outside.wrong_code");
    let sent = outside::request_code(&system, "al\u{131}@example.com", None)
        .await?
        .expect("a code");
    assert_eq!(sent.email, "ali@example.com");
    Ok(())
}

/// A new code ends the address's codes before it, so a guess is tried against
/// one live code and not against every code a stranger had mailed to it.
/// Another address keeps its own.
#[tokio::test]
async fn a_new_code_ends_the_address_s_earlier_ones() -> Result<()> {
    let db = Db::in_memory().await?;
    workspace(&db, "learn").await?;
    let system = Ctx::system(&db, &Store::in_memory(), "learn").await?;
    let first = outside::request_code(&system, "ada@example.com", None)
        .await?
        .expect("a code");
    let other = outside::request_code(&system, "eve@example.com", None)
        .await?
        .expect("a code");
    let second = outside::request_code(&system, "Ada@Example.com", None)
        .await?
        .expect("a code");
    let ended = outside::prove(&system, "ada@example.com", &first.code, None)
        .await
        .expect_err("an earlier code is ended by the next");
    assert_eq!(ended.code, "trainings.outside.wrong_code");
    outside::prove(&system, "ada@example.com", &second.code, None).await?;
    outside::prove(&system, "eve@example.com", &other.code, None).await?;
    Ok(())
}

/// One address is mailed `CODES_PER_ADDRESS` codes in a window, however its
/// letters are cased. Past that nothing is made, and the code mailed last
/// still signs in. Another address is not held back, and a window later the
/// address is mailed again.
#[tokio::test]
async fn an_address_is_mailed_a_bounded_number_of_codes() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "learn").await?;
    let system = Ctx::system(&db, &Store::in_memory(), "learn").await?;
    let mut last = None;
    for round in 0..outside::CODES_PER_ADDRESS {
        let typed = if round % 2 == 0 {
            "ada@example.com"
        } else {
            "ADA@example.com"
        };
        last = outside::request_code(&system, typed, None).await?;
        assert!(last.is_some(), "code {round} was not made");
    }
    let held = outside::request_code(&system, "Ada@Example.com", None).await?;
    assert!(held.is_none(), "a code past the cap was made");
    assert!(
        outside::request_code(&system, "eve@example.com", None)
            .await?
            .is_some(),
        "another address was held back"
    );
    let last = last.expect("the last code");
    outside::prove(&system, "ada@example.com", &last.code, None).await?;

    handle
        .conn()
        .query("UPDATE course_learner_mailed SET since = time::now() - 2h")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(
        outside::request_code(&system, "ada@example.com", None)
            .await?
            .is_some(),
        "a window later the address was still held back"
    );
    Ok(())
}

#[tokio::test]
async fn a_free_course_keeps_an_outside_learner_s_progress() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let staff = signed_in(&db, &handle, "acme", "sam@example.com", Role::Staff).await?;
    let (course, draft) = drafted(&mia).await?;
    let early = outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: None,
        },
    )
    .await
    .expect_err("a draft is not on the site");
    assert_eq!(early.code, "trainings.course_not_published");
    let published = learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    let course = published
        .into_iter()
        .find(|row| row.code == "FIRE-1")
        .expect("published");
    let refused = outside::offer(
        &staff,
        OutsideOffer {
            course: course.id.clone(),
            price_kurus: None,
        },
    )
    .await
    .expect_err("staff do not open the site");
    assert_eq!(refused.code, "trainings.admin_only");
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.id.clone(),
            price_kurus: None,
        },
    )
    .await?;
    let lesson = lesson_of(&handle, &draft).await?;
    let before = outside::page(&handle, Some("fire-1"), None, "TRY").await?;
    let html = outside::html("en", &before, None, None);
    assert!(html.contains("Fire safety"), "{html}");
    assert!(html.contains("Free"), "{html}");
    assert!(html.contains("name=\"email\""), "{html}");
    assert!(!html.contains("the parties agree"), "{html}");
    let system = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let bad = outside::sign_up(&system, "not-an-email")
        .await
        .expect_err("an e-mail");
    assert_eq!(bad.code, "trainings.outside.email");
    let learner = outside::sign_up(&system, "Ada@Example.com").await?;
    let again = outside::sign_up(&system, "ada@example.com").await?;
    assert_eq!(again.id, learner.id);
    let closed = outside::mark(&system, &learner.id, &lesson)
        .await
        .expect_err("not admitted yet");
    assert_eq!(closed.code, "trainings.outside.not_in");
    let seat = outside::join(&system, &learner.id, &course.id).await?;
    assert!(seat.admitted);
    assert!(seat.payment.is_none());
    let priced = outside::pay(&system, &learner.id, &course.id, ask("demo", None))
        .await
        .expect_err("a free course is not paid");
    assert_eq!(priced.code, "trainings.outside.price");
    let marked = outside::mark(&system, &learner.id, &lesson).await?;
    let kept = outside::mark(&system, &learner.id, &lesson).await?;
    assert_eq!(kept.id, marked.id);
    assert_eq!(ids(&handle, "course_progress").await?.len(), 1);
    let removed = handle
        .conn()
        .query("DELETE type::record('course_progress', $id)")
        .bind(("id", marked.id))
        .await
        .map_err(AppError::from)?
        .check();
    assert_eq!(
        AppError::from(removed.expect_err("progress is kept")).code,
        "trainings.kept"
    );
    assert!(ids(&handle, "course_enrolment").await?.is_empty());
    assert!(ids(&handle, "employees").await?.is_empty());
    let shown = outside::page(&handle, Some("fire-1"), Some(&learner.id), "TRY").await?;
    let html = outside::html("en", &shown, None, None);
    assert!(html.contains("Leave the building"), "{html}");
    Ok(())
}

#[tokio::test]
async fn a_priced_course_admits_when_demo_is_done_and_not_before() -> Result<()> {
    engine::clear_script();
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let (course, draft) = drafted(&mia).await?;
    learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: Some(2500),
        },
    )
    .await?;
    let lesson = lesson_of(&handle, &draft).await?;
    let early = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let learner = outside::sign_up(&early, "learner@example.com").await?;
    let unpaid = outside::pay(&early, &learner.id, &course, ask("demo", None))
        .await
        .expect_err("payment is not on");
    assert_eq!(unpaid.code, "trainings.outside.no_payment");
    let blocked = outside::mark(&early, &learner.id, &lesson)
        .await
        .expect_err("not paid");
    assert_eq!(blocked.code, "trainings.outside.not_in");
    let shown = outside::page(&handle, Some("FIRE-1"), Some(&learner.id), "TRY").await?;
    let html = outside::html("en", &shown, None, None);
    assert!(html.contains("25.00 TRY"), "{html}");
    assert!(html.contains("name=\"provider\""), "{html}");
    for (code, price) in [("JPY", "2500 JPY"), ("KWD", "2.500 KWD")] {
        let shown = outside::page(&handle, Some("FIRE-1"), Some(&learner.id), code).await?;
        let html = outside::html("en", &shown, None, None);
        assert!(html.contains(price), "{html}");
    }

    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    plan::keep(&db, "acme", trial()).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let failed = outside::pay(&ctx, &learner.id, &course, ask("demo", None)).await?;
    assert_eq!(failed.state, "failed");
    assert!(!failed.admitted);
    assert!(ids(&handle, "course_progress").await?.is_empty());

    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    let paid = outside::pay(&ctx, &learner.id, &course, ask("demo", None)).await?;
    assert_eq!(paid.state, "done");
    assert!(paid.admitted);
    assert!(paid.link.len() > 8);
    let opened = xlarge_module_payment::published::opened(&ctx, &paid.payment).await?;
    assert_eq!(opened.document_kind, "course");
    assert_eq!(opened.document_id, format!("{}:{course}", learner.id));
    assert_eq!(opened.amount_kurus, 2500);
    let again = outside::pay(&ctx, &learner.id, &course, ask("demo", None)).await?;
    assert_eq!(again.payment, paid.payment);
    let settled = outside::settle(&ctx, &learner.id, &course).await?;
    assert!(settled.admitted);
    assert_eq!(ids(&handle, "payment_transaction").await?.len(), 1);
    outside::mark(&ctx, &learner.id, &lesson).await?;
    assert_eq!(ids(&handle, "course_progress").await?.len(), 1);
    assert!(ids(&handle, "course_enrolment").await?.is_empty());
    let shown = outside::page(&handle, Some("FIRE-1"), Some(&learner.id), "TRY").await?;
    let html = outside::html("en", &shown, None, None);
    assert!(html.contains("Leave the building"), "{html}");
    engine::clear_script();
    xlarge_module_trainings::extend(&handle).await?;
    let refund = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == "payment.refund")
        .expect("registered action");
    let part = (refund.handler)(
        ctx.clone(),
        serde_json::json!({"id":paid.payment,"amountKurus":100}),
    )
    .await?;
    assert_eq!(part["takenBack"], false);
    let partial = outside::page(&handle, Some("FIRE-1"), Some(&learner.id), "TRY").await?;
    assert!(outside::html("en", &partial, None, None).contains("Part of your course fee"));
    assert!(outside::join(&ctx, &learner.id, &course).await?.admitted);
    (refund.handler)(
        ctx.clone(),
        serde_json::json!({"id":paid.payment,"amountKurus":2400,"takeBack":true}),
    )
    .await?;
    assert!(!outside::join(&ctx, &learner.id, &course).await?.admitted);
    let closed = outside::page(&handle, Some("FIRE-1"), Some(&learner.id), "TRY").await?;
    assert!(outside::html("en", &closed, None, None).contains("course access ended"));
    assert!(outside::mark(&ctx, &learner.id, &lesson).await.is_err());
    assert_eq!(ids(&handle, "course_progress").await?.len(), 1);
    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    let repaid = outside::pay(&ctx, &learner.id, &course, ask("demo", None)).await?;
    engine::clear_script();
    assert_ne!(repaid.payment, paid.payment);
    assert!(repaid.admitted);
    assert_eq!(engine::opened(&ctx, &paid.payment).await?.state, "refunded");
    Ok(())
}

#[tokio::test]
async fn a_transfer_admits_while_the_payment_stays_pending() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let (course, _) = drafted(&mia).await?;
    learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: Some(2500),
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Lira', bank = 'Demo Bank', iban = $iban,
                 currency = 'TRY', ledger_account = '102'",
        )
        .bind(("iban", TRY_IBAN))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: Some(TRY_IBAN.into()),
            currency: Some("TRY".into()),
            version: 0,
        },
    )
    .await?;
    let learner = outside::sign_up(&ctx, "learner@example.com").await?;
    let paid = outside::pay(&ctx, &learner.id, &course, ask("transfer", None)).await?;
    assert_eq!(paid.state, "pending");
    assert_eq!(paid.provider, "transfer");
    assert!(paid.admitted);
    let settled = outside::settle(&ctx, &learner.id, &course).await?;
    assert!(settled.admitted);
    assert_eq!(settled.payment.as_deref(), Some(paid.payment.as_str()));
    let opened = engine::opened(&ctx, &paid.payment).await?;
    assert_eq!(opened.state, "pending");
    assert_eq!(opened.document_kind, "course");
    assert_eq!(ids(&handle, "course_enrolment").await?.len(), 0);
    Ok(())
}

#[tokio::test]
async fn iyzico_admits_only_after_the_signed_notice() -> Result<()> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let fake = Fake::new("acme-key", "acme-secret")?;
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let (course, lesson_revision) = drafted(&mia).await?;
    learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: Some(2500),
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "iyzico".into(),
            enabled: true,
            live: false,
            api_key: Some("acme-key".into()),
            secret: Some("acme-secret".into()),
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let door: &'static StandIn = Box::leak(Box::new(StandIn {
        egress: fake.egress(),
    }));
    xlarge_module_payment::port::wire(door);
    let learner = outside::sign_up(&ctx, "learner@example.com").await?;
    let lesson = lesson_of(&handle, &lesson_revision).await?;
    let pending = outside::pay(&ctx, &learner.id, &course, ask("iyzico", Some(payer()))).await?;
    assert_eq!(pending.state, "pending");
    assert!(!pending.admitted);
    assert!(
        pending
            .page
            .as_ref()
            .is_some_and(|url| url.contains("tok-"))
    );
    let too_soon = outside::mark(&ctx, &learner.id, &lesson)
        .await
        .expect_err("not paid");
    assert_eq!(too_soon.code, "trainings.outside.not_in");
    let bad = outside::noted(
        &ctx,
        NoticeIn {
            signature: Some("not-the-signature".into()),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            token: fake.token_for(&pending.payment),
            conversation_id: pending.payment.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await
    .expect_err("a bad signature writes nothing");
    assert_eq!(bad.code, "payment.bad_signature");
    let header = fake.webhook_header("CHECKOUT_FORM_AUTH", "pay-1", &pending.payment, "SUCCESS");
    let admitted = outside::noted(
        &ctx,
        NoticeIn {
            signature: Some(header),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            token: fake.token_for(&pending.payment),
            conversation_id: pending.payment.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await?
    .expect("the course");
    assert_eq!(admitted, course);
    let settled = outside::settle(&ctx, &learner.id, &course).await?;
    assert!(settled.admitted);
    outside::mark(&ctx, &learner.id, &lesson).await?;
    let kept = format!(
        "{:?}{:?}",
        ids(&handle, "course_learner").await?,
        ids(&handle, "course_payment").await?
    );
    assert!(!kept.contains("11111111111"), "{kept}");
    xlarge_module_trainings::extend(&handle).await?;
    let actions = xlarge_module_payment::actions::definitions();
    let review = actions
        .iter()
        .find(|a| a.name == "payment.refundable")
        .expect("review");
    let refund = actions
        .iter()
        .find(|a| a.name == "payment.refund")
        .expect("refund");
    let id = &pending.payment;
    let shown = (review.handler)(ctx.clone(), serde_json::json!({"id":id})).await?;
    assert_eq!(shown["panel"], true);
    assert_eq!(shown["choice"], true);
    let part = serde_json::json!({"id":id,"amount":"15,50","version":shown["version"],"seenUsage":shown["usage"],"choice":"keep","recordPanel":true});
    let paid = (refund.handler)(ctx.clone(), part.clone()).await?;
    assert_eq!(paid["refundedKurus"], 1550);
    assert_eq!(paid["takenBack"], false);
    assert!(outside::join(&ctx, &learner.id, &course).await?.admitted);
    assert!((refund.handler)(ctx.clone(), part).await.is_err());
    let full = serde_json::json!({"id":id,"amount":"9,50","version":paid["version"],"seenUsage":shown["usage"],"choice":"take","recordPanel":true});
    let paid = (refund.handler)(ctx.clone(), full).await?;
    assert_eq!(paid["state"], "refunded");
    assert_eq!(paid["takenBack"], true);
    assert!(!outside::join(&ctx, &learner.id, &course).await?.admitted);
    Ok(())
}

#[tokio::test]
async fn an_outside_learner_gets_the_quiz_and_a_certificate_a_stranger_can_check() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let (course, _draft) = drafted(&mia).await?;
    learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: None,
        },
    )
    .await?;
    let system = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let learner = outside::sign_up_named(&system, "Ada@Example.com", Some("Ada Lovelace")).await?;
    assert_eq!(learner.name.as_deref(), Some("Ada Lovelace"));
    outside::join(&system, &learner.id, &course).await?;

    // The learner sees the questions and never the correct index.
    let quiz = outside::quiz_of(&handle, &learner.id, &course)
        .await?
        .expect("a quiz");
    assert!(quiz.named);
    assert_eq!(quiz.questions.len(), 5);
    assert!(quiz.score.is_none());
    assert!(!quiz.passed);
    let shown = outside::page(&handle, Some("fire-1"), Some(&learner.id), "TRY").await?;
    let html = outside::html("en", &shown, None, None);
    assert!(html.contains("Question 1"), "{html}");
    assert!(html.contains("name=\"q0\""), "{html}");
    assert!(!html.contains("correct"), "{html}");

    // Every question answered: a short paper is refused by the engine.
    let short = outside::take_quiz(&system, &learner.id, &course, vec![0], None)
        .await
        .expect_err("a short paper");
    assert_eq!(short.code, "trainings.bad_answer");
    let passed = outside::take_quiz(&system, &learner.id, &course, vec![0; 5], None).await?;
    assert_eq!(passed.score, 100);
    assert!(passed.passed);
    let code = passed.certificate.expect("a certificate");
    assert_eq!(ids(&handle, "course_attempt").await?.len(), 1);
    assert_eq!(ids(&handle, "course_certificate").await?.len(), 1);

    // The public page says the name, the course and the day, and nothing else.
    let view = outside::certificate_by_code(&handle, &code)
        .await?
        .expect("the certificate");
    assert_eq!(view.name, "Ada Lovelace");
    assert_eq!(view.course, "Fire safety");
    assert_eq!(view.date.len(), 10);
    let page = outside::verify_html("en", Some(&view));
    assert!(page.contains("Ada Lovelace"), "{page}");
    assert!(page.contains("Fire safety"), "{page}");
    assert!(!page.contains("ada@"), "{page}");
    assert!(
        outside::certificate_by_code(&handle, "nothing-matches")
            .await?
            .is_none()
    );

    // The file is a PDF, printed by the platform's typesetter.
    let pdf = outside::certificate_pdf("en", &view)?;
    assert!(pdf.starts_with(b"%PDF"), "not a pdf");

    // The same revision is handed in once. A second call returns what was stored.
    let again = outside::take_quiz(&system, &learner.id, &course, vec![1; 5], None).await?;
    assert_eq!(again.score, 100);
    assert!(again.passed);
    assert_eq!(again.certificate.as_deref(), Some(code.as_str()));
    assert_eq!(ids(&handle, "course_attempt").await?.len(), 1);
    assert_eq!(ids(&handle, "course_certificate").await?.len(), 1);

    // An attempt and a certificate are kept.
    let some = ids(&handle, "course_certificate").await?.remove(0);
    let removed = handle
        .conn()
        .query("DELETE type::record('course_certificate', $id)")
        .bind(("id", some))
        .await
        .map_err(AppError::from)?
        .check();
    assert_eq!(
        AppError::from(removed.expect_err("a certificate is kept")).code,
        "trainings.kept"
    );
    Ok(())
}

#[tokio::test]
async fn a_certificate_code_is_random_and_an_old_one_still_verifies() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let (course, _draft) = drafted(&mia).await?;
    learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: None,
        },
    )
    .await?;
    let system = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let learner = outside::sign_up_named(&system, "ada@example.com", Some("Ada Lovelace")).await?;
    outside::join(&system, &learner.id, &course).await?;

    // Sixteen passes, one learner each: a revision is sat once, and each code
    // is a secret, not a sortable id. Ada has joined and has not sat.
    let mut codes = Vec::new();
    for n in 0..16 {
        let one =
            outside::sign_up_named(&system, &format!("ada{n}@example.com"), Some("Ada")).await?;
        outside::join(&system, &one.id, &course).await?;
        let passed = outside::take_quiz(&system, &one.id, &course, vec![0; 5], None).await?;
        codes.push(passed.certificate.expect("a certificate"));
    }
    for code in &codes {
        assert_eq!(code.len(), 64, "{code}");
        assert!(code.bytes().all(|byte| byte.is_ascii_hexdigit()), "{code}");
    }

    // No two share a prefix, so the next one is not the last one plus one.
    let mut starts: Vec<&str> = codes.iter().map(|code| &code[..8]).collect();
    starts.sort();
    starts.dedup();
    assert_eq!(starts.len(), codes.len(), "{codes:?}");
    for pair in codes.windows(2) {
        assert!(!pair[1].starts_with(&pair[0]), "{codes:?}");
        assert!(!pair[0].starts_with(&pair[1]), "{codes:?}");
    }

    // And they do not come out in the order they were issued, the way a ULID
    // made inside one millisecond would.
    let mut sorted = codes.clone();
    sorted.sort();
    assert_ne!(codes, sorted, "{codes:?}");

    // The lookup is exact: one character changed, a truncation, and a code of
    // the right shape that was never issued each find nothing.
    let known = codes.last().expect("a code").clone();
    let mut near = known.clone().into_bytes();
    let last = near.len() - 1;
    near[last] = if near[last] == b'0' { b'1' } else { b'0' };
    let near = String::from_utf8(near).expect("hex");
    assert_ne!(near, known);
    assert!(
        outside::certificate_by_code(&handle, &near)
            .await?
            .is_none()
    );
    assert!(
        outside::certificate_by_code(&handle, &known[..known.len() - 1])
            .await?
            .is_none()
    );
    assert!(
        outside::certificate_by_code(&handle, "0123456789abcdef0123456789abcdef")
            .await?
            .is_none()
    );

    // A certificate printed before this fix carries a ULID. It still verifies.
    let failed = outside::take_quiz(&system, &learner.id, &course, vec![1; 5], None).await?;
    assert!(!failed.passed);
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM course_attempt
             WHERE learner = type::record('course_learner', $learner)
               AND course = type::record('course', $course)
               AND passed = false
             ORDER BY taken_at DESC, id DESC LIMIT 1",
        )
        .bind(("learner", learner.id.clone()))
        .bind(("course", course.clone()))
        .await
        .map_err(AppError::from)?;
    let attempts: Vec<String> = response.take(0).map_err(AppError::from)?;
    let attempt = attempts.into_iter().next().expect("the failed attempt");
    let old = xlarge_platform::ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('course_certificate', $id) SET
                 attempt = type::record('course_attempt', $attempt),
                 learner = type::record('course_learner', $learner),
                 course = type::record('course', $course),
                 name = $name, course_title = $title, code = $code;",
        )
        .bind(("id", xlarge_platform::ids::new_id()))
        .bind(("attempt", attempt))
        .bind(("learner", learner.id.clone()))
        .bind(("course", course.clone()))
        .bind(("name", "Old Timer".to_string()))
        .bind(("title", "Fire safety".to_string()))
        .bind(("code", old.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let view = outside::certificate_by_code(&handle, &old)
        .await?
        .expect("the old code");
    assert_eq!(view.code, old);
    assert_eq!(view.name, "Old Timer");
    Ok(())
}

#[tokio::test]
async fn a_second_sitting_of_the_same_revision_returns_the_first() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let (course, _draft) = drafted(&mia).await?;
    learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: None,
        },
    )
    .await?;
    let system = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let learner = outside::sign_up_named(&system, "ada@example.com", Some("Ada Lovelace")).await?;
    outside::join(&system, &learner.id, &course).await?;

    let failed = outside::take_quiz(&system, &learner.id, &course, vec![1; 5], None).await?;
    assert!(!failed.passed);
    let again = outside::take_quiz(&system, &learner.id, &course, vec![0; 5], None).await?;
    assert_eq!(again.score, failed.score);
    assert!(!again.passed);
    assert!(again.certificate.is_none());
    assert_eq!(ids(&handle, "course_attempt").await?.len(), 1);
    assert!(ids(&handle, "course_certificate").await?.is_empty());

    let other = outside::sign_up_named(&system, "bea@example.com", Some("Bea")).await?;
    outside::join(&system, &other.id, &course).await?;
    let passed = outside::take_quiz(&system, &other.id, &course, vec![0; 5], None).await?;
    let code = passed.certificate.expect("a certificate");
    let repeat = outside::take_quiz(&system, &other.id, &course, vec![0; 5], None).await?;
    assert_eq!(repeat.score, 100);
    assert!(repeat.passed);
    assert_eq!(repeat.certificate.as_deref(), Some(code.as_str()));
    assert_eq!(ids(&handle, "course_attempt").await?.len(), 2);
    assert_eq!(ids(&handle, "course_certificate").await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_later_failure_does_not_show_an_older_certificate() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let (course, _draft) = drafted(&mia).await?;
    let published = learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(1),
        },
    )
    .await?;
    outside::offer(
        &mia,
        OutsideOffer {
            course: course.clone(),
            price_kurus: None,
        },
    )
    .await?;
    let system = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let learner = outside::sign_up_named(&system, "ada@example.com", Some("Ada Lovelace")).await?;
    outside::join(&system, &learner.id, &course).await?;
    let passed = outside::take_quiz(&system, &learner.id, &course, vec![0; 5], None).await?;
    let code = passed.certificate.expect("the first certificate");

    let version = published
        .iter()
        .find(|row| row.id == course)
        .expect("the course")
        .version;
    for n in 1..=5 {
        learning::save_question(
            &mia,
            QuestionSave {
                course: course.clone(),
                id: None,
                prompt: format!("Next {n}"),
                choices: "Yes\nNo".into(),
                correct: 0,
            },
        )
        .await?;
    }
    learning::publish(
        &mia,
        xlarge_module_trainings::model::CourseAt {
            id: course.clone(),
            version: Some(version),
        },
    )
    .await?;

    let failed = outside::take_quiz(&system, &learner.id, &course, vec![1; 5], None).await?;
    assert_eq!(failed.score, 0);
    assert!(!failed.passed);
    assert!(
        failed.certificate.is_none(),
        "a failed score must not carry {code}"
    );
    let quiz = outside::quiz_of(&handle, &learner.id, &course)
        .await?
        .expect("the new quiz");
    assert_eq!(quiz.score, Some(0));
    assert!(!quiz.passed);
    assert!(quiz.certificate.is_none(), "the page must not show {code}");
    Ok(())
}

/// A code is gone once it is spent, and the sweep takes the ones nobody
/// answered: a row that stayed let anybody who can ask
/// for codes grow the table for ever.
#[tokio::test]
async fn a_spent_code_is_gone_and_the_sweep_takes_the_expired_ones() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "learn").await?;
    let system = Ctx::system(&db, &Store::in_memory(), "learn").await?;

    // Spent: the row is gone, so the code opens nothing a second time and
    // nothing is left behind.
    let sent = outside::request_code(&system, "ada@example.com", None)
        .await?
        .expect("a code");
    assert_eq!(ids(&handle, "course_learner_code").await?.len(), 1);
    outside::prove(&system, "ada@example.com", &sent.code, None).await?;
    assert!(
        ids(&handle, "course_learner_code").await?.is_empty(),
        "a spent code stayed"
    );

    // Nobody answered: the sweep takes the expired one and leaves the live one.
    outside::request_code(&system, "eve@example.com", None)
        .await?
        .expect("a code");
    let live = outside::request_code(&system, "ada@example.com", None)
        .await?
        .expect("a code");
    let eve = identity::pseudonym(&handle, "eve@example.com").await?;
    handle
        .conn()
        .query(
            "UPDATE course_learner_code SET expires_at = <datetime> '2000-01-01T00:00:00Z'
             WHERE address = $address",
        )
        .bind(("address", eve))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_platform::door::sweep(&handle, system.now()).await?;
    let left = ids(&handle, "course_learner_code").await?;
    assert_eq!(left.len(), 1, "the expired code stayed: {left:?}");
    outside::prove(&system, "ada@example.com", &live.code, None).await?;
    assert!(
        ids(&handle, "course_learner_code").await?.is_empty(),
        "a spent code stayed"
    );
    Ok(())
}

/// A workspace without this module is swept as it always was: the sweeper
/// names a table that is not there.
#[tokio::test]
async fn a_workspace_without_the_module_is_swept_as_before() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "bare".into(),
            name: "bare".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("bare")?).await?;
    identity::migrate(&handle).await?;
    let system = Ctx::system(&db, &Store::in_memory(), "bare").await?;
    xlarge_platform::door::sweep(&handle, system.now()).await?;
    Ok(())
}
