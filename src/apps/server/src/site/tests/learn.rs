//! Signing in to the public courses. An address is proved by the code mailed
//! to it, whether or not a learner already has it.

use super::*;

use xlarge_module_payment::model::Save as PaymentSave;
use xlarge_module_payment::settings;
use xlarge_module_trainings::learning;
use xlarge_module_trainings::model::{CourseAt, LessonSave, NewCourse, QuestionSave};
use xlarge_module_trainings::outside;
use xlarge_module_trainings::outside::OutsideOffer;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::identity::Role;

const HOST: &str = "acme.sites.test";

struct Site {
    app: Router,
    db: Db,
    handle: xlarge_platform::db::Handle,
    ctx: xlarge_platform::context::Ctx,
}

async fn site() -> Site {
    site_with(true).await
}

/// A workspace with the trainings module migrated, live or switched off.
async fn site_with(trainings_live: bool) -> Site {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_departments::migrate(&handle)
        .await
        .expect("departments");
    xlarge_module_employees::migrate(&handle)
        .await
        .expect("employees");
    xlarge_module_trainings::migrate(&handle)
        .await
        .expect("trainings");
    if trainings_live {
        for module in ["departments", "employees", "trainings"] {
            xlarge_platform::entitlement::grant(&db, "acme", module, None, None)
                .await
                .expect("a grant");
        }
    }
    let ctx = xlarge_platform::context::Ctx::system(
        &db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
    )
    .await
    .expect("the machine");
    let app = app_router(api_for(
        db.clone(),
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    Site {
        app,
        db,
        handle,
        ctx,
    }
}

impl Site {
    /// The form a visitor sends to `/learn`: the session secret the answer
    /// sets, when it sets one, and the page.
    async fn sends(&self, fields: &[(&str, &str)]) -> (Option<String>, String) {
        let form = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", form_escape(value)))
            .collect::<Vec<_>>()
            .join("&");
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/learn")
                    .header("host", HOST)
                    .header("accept-language", "en")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from(form))
                    .expect("a request"),
            )
            .await
            .expect("a response");
        assert_eq!(response.status().as_u16(), 200);
        let secret = response
            .headers()
            .get(axum::http::header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .and_then(outside::learner_from);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        (secret, String::from_utf8_lossy(&bytes).to_string())
    }

    async fn opens(&self, secret: &str) -> Option<String> {
        outside::learner_id(&self.handle, secret)
            .await
            .expect("a session read")
    }

    async fn posts(
        &self,
        path: &str,
        cookie: Option<&str>,
        fields: &[(&str, &str)],
    ) -> (u16, String) {
        let form = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", form_escape(value)))
            .collect::<Vec<_>>()
            .join("&");
        let mut builder = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", HOST)
            .header("accept-language", "en")
            .header("content-type", "application/x-www-form-urlencoded");
        if let Some(cookie) = cookie {
            builder = builder.header("cookie", cookie);
        }
        let response = self
            .app
            .clone()
            .oneshot(builder.body(Body::from(form)).expect("a request"))
            .await
            .expect("a response");
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    async fn gets(&self, path: &str, cookie: Option<&str>) -> (u16, String) {
        let mut builder = Request::builder()
            .method("GET")
            .uri(path)
            .header("host", HOST)
            .header("accept-language", "en");
        if let Some(cookie) = cookie {
            builder = builder.header("cookie", cookie);
        }
        let response = self
            .app
            .clone()
            .oneshot(builder.body(Body::empty()).expect("a request"))
            .await
            .expect("a response");
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    async fn rows(&self, table: &str) -> usize {
        let mut response = self
            .handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM type::table($table)")
            .bind(("table", table.to_string()))
            .await
            .expect("a count");
        let ids: Vec<String> = response.take(0).expect("a count");
        ids.len()
    }
}

async fn admin(site: &Site) -> Ctx {
    let token = session_for(&site.handle, "mia@example.com", Role::Manager).await;
    Ctx::open(
        &site.db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
        &token,
    )
    .await
    .expect("an admin")
}

async fn publish_and_offer(
    admin: &Ctx,
    code: &str,
    title: &str,
    price_kurus: Option<i64>,
) -> String {
    let rows = learning::draft(
        admin,
        NewCourse {
            code: code.into(),
            title: title.into(),
            summary: Some("How to leave".into()),
            training: None,
            method: None,
            iso: None,
            pass_mark: Some(80),
        },
    )
    .await
    .expect("a draft");
    let course = rows
        .into_iter()
        .find(|row| row.code == code.to_uppercase())
        .expect("the course");
    let lessons = learning::save_lesson(
        admin,
        LessonSave {
            course: course.id.clone(),
            id: None,
            title: "Leave the building".into(),
            kind: "text".into(),
            body: Some("Walk to the door.".into()),
            file: None,
        },
    )
    .await
    .expect("a lesson");
    let lesson = lessons.into_iter().next().expect("a lesson").id;
    for n in 1..=5 {
        learning::save_question(
            admin,
            QuestionSave {
                course: course.id.clone(),
                id: None,
                prompt: format!("Question {n}"),
                choices: "Yes\nNo".into(),
                correct: 0,
            },
        )
        .await
        .expect("a question");
    }
    learning::publish(
        admin,
        CourseAt {
            id: course.id.clone(),
            version: Some(1),
        },
    )
    .await
    .expect("published");
    outside::offer(
        admin,
        OutsideOffer {
            course: course.id.clone(),
            price_kurus,
        },
    )
    .await
    .expect("on the site");
    lesson
}

struct Courses {
    site: Site,
    free_lesson: String,
    cookie: String,
}

async fn courses() -> Courses {
    let site = site().await;
    xlarge_module_payment::migrate(&site.handle)
        .await
        .expect("payment");
    xlarge_platform::entitlement::grant(&site.db, "acme", "payment", None, None)
        .await
        .expect("a payment grant");
    xlarge_platform::plan::keep(
        &site.db,
        "acme",
        xlarge_platform::plan::Draft {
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
        },
    )
    .await
    .expect("a trial");
    settings::save(
        &site.ctx,
        PaymentSave {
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
    .await
    .expect("demo");
    let admin = admin(&site).await;
    let free_lesson = publish_and_offer(&admin, "fire-1", "Fire safety", None).await;
    publish_and_offer(&admin, "fire-2", "Fire marshal", Some(2500)).await;
    let learner = outside::sign_up_named(&site.ctx, "ada@example.com", Some("Ada Lovelace"))
        .await
        .expect("a learner");
    let secret = outside::issue_session(&site.ctx, &learner.id)
        .await
        .expect("a session");
    Courses {
        site,
        free_lesson,
        cookie: outside::learn_cookie(&secret),
    }
}

/// A workspace whose trainings module is off has no courses on its site: the
/// index, a course and a sign-in all answer 404, and no code is made for the
/// address.
#[tokio::test]
async fn learn_is_not_there_without_trainings() {
    let site = site_with(false).await;
    for path in ["/learn", "/learn/SAFETY"] {
        let (status, _, body) = send(&site.app, "GET", HOST, path, "en").await;
        assert_eq!(status, 404, "{path}: {body}");
        let (status, _, body) =
            post_form(&site.app, HOST, path, "en", "email=ada%40example.com").await;
        assert_eq!(status, 404, "{path}: {body}");
    }
    let mut response = site
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM course_learner_code")
        .await
        .expect("the codes");
    let codes: Vec<String> = response.take(0).expect("the codes");
    assert!(codes.is_empty(), "{codes:?}");
}

/// While trainings is read-only the site course pages still read, and take
/// no new sign-in, enrolment, answer or payment. While only payment is
/// read-only the priced course does not open, and the free one still does.
#[tokio::test]
async fn a_read_only_trainings_takes_nothing_new_from_the_site() {
    let courses = courses().await;
    let site = &courses.site;
    let platform = site.db.platform().await.expect("the platform");
    let code = outside::request_code(&site.ctx, "new@example.com", None)
        .await
        .expect("a code")
        .expect("a code to mail");
    xlarge_platform::entitlement::mark_read_only(&platform, "acme", &["trainings".to_string()])
        .await
        .expect("read-only");
    let not_now = xlarge_platform::i18n::say_from(
        xlarge_module_trainings::dictionary,
        "en",
        "trainings.outside.not_now",
        &[],
    );
    assert_ne!(not_now, "trainings.outside.not_now");
    let payment_not_now = xlarge_platform::i18n::say_from(
        xlarge_module_trainings::dictionary,
        "en",
        "trainings.outside.payment_not_now",
        &[],
    );
    assert_ne!(payment_not_now, "trainings.outside.payment_not_now");

    let (status, body) = site
        .posts(
            "/learn/fire-1",
            Some(&courses.cookie),
            &[("lesson", courses.free_lesson.as_str())],
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(&not_now), "{body}");

    let quiz = [
        ("quiz", "1"),
        ("q0", "0"),
        ("q1", "0"),
        ("q2", "0"),
        ("q3", "0"),
        ("q4", "0"),
    ];
    let (status, body) = site
        .posts("/learn/fire-1", Some(&courses.cookie), &quiz)
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(&not_now), "{body}");

    let (status, body) = site
        .posts(
            "/learn/fire-2",
            Some(&courses.cookie),
            &[("provider", "demo")],
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(&not_now), "{body}");

    let (status, body) = site
        .posts("/learn", None, &[("email", "new@example.com")])
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(&not_now), "{body}");

    let (secret, body) = site
        .sends(&[("email", "new@example.com"), ("one_time_code", &code.code)])
        .await;
    assert_eq!(secret, None, "{body}");
    assert!(body.contains(&not_now), "{body}");

    for table in [
        "course_payment",
        "course_progress",
        "course_attempt",
        "course_certificate",
        "payment_transaction",
    ] {
        assert_eq!(site.rows(table).await, 0, "{table}");
    }
    assert_eq!(site.rows("course_learner_code").await, 1, "code kept");
    assert_eq!(site.rows("course_learner").await, 1, "no new learner");
    assert_eq!(
        site.rows("course_learner_session").await,
        1,
        "no new session"
    );
    let (status, _, body) = send(&site.app, "GET", HOST, "/learn/fire-1", "en").await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Fire safety"), "{body}");

    xlarge_platform::entitlement::clear_read_only_in(&platform, "acme", &["trainings".to_string()])
        .await
        .expect("writable trainings");
    xlarge_platform::entitlement::mark_read_only(&platform, "acme", &["payment".to_string()])
        .await
        .expect("read-only payment");

    let (status, body) = site
        .posts(
            "/learn/fire-2",
            Some(&courses.cookie),
            &[("provider", "demo")],
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(&payment_not_now), "{body}");
    assert!(!body.contains(&not_now), "{body}");
    assert_eq!(
        site.rows("payment_transaction").await,
        0,
        "payment_transaction"
    );
    assert_eq!(site.rows("course_payment").await, 0, "priced course seat");

    let (status, body) = site
        .posts("/learn/fire-1", Some(&courses.cookie), &[])
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains(&not_now), "{body}");
    assert!(body.contains("Leave the building"), "{body}");
    assert_eq!(site.rows("course_payment").await, 1, "free course seat");
}

/// A learner already enrolled in a free course who only opens its page while
/// trainings is read-only reads it without the not-now notice.
#[tokio::test]
async fn a_read_only_course_page_read_by_an_enrolled_learner_shows_no_notice() {
    let courses = courses().await;
    let site = &courses.site;
    let (status, body) = site
        .posts("/learn/fire-1", Some(&courses.cookie), &[])
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Leave the building"), "{body}");
    let platform = site.db.platform().await.expect("the platform");
    xlarge_platform::entitlement::mark_read_only(&platform, "acme", &["trainings".to_string()])
        .await
        .expect("read-only");
    let not_now = xlarge_platform::i18n::say_from(
        xlarge_module_trainings::dictionary,
        "en",
        "trainings.outside.not_now",
        &[],
    );
    assert_ne!(not_now, "trainings.outside.not_now");
    let (status, body) = site.gets("/learn/fire-1", Some(&courses.cookie)).await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains(&not_now), "{body}");
    assert!(body.contains("Leave the building"), "{body}");
}

/// Past its address's cap an ask is answered as every ask is, after the same
/// floor, and mails nothing: the code mailed last still signs in.
#[tokio::test]
async fn an_address_past_its_cap_is_answered_alike_and_its_code_stands() {
    let site = site().await;
    let (_, first) = site.sends(&[("email", "ada@example.com")]).await;
    let mut last = None;
    for _ in 1..outside::CODES_PER_ADDRESS {
        last = outside::request_code(&site.ctx, "ada@example.com", None)
            .await
            .expect("a code");
    }
    let last = last.expect("the last code mailed");

    let started = std::time::Instant::now();
    let (secret, held) = site.sends(&[("email", "ada@example.com")]).await;
    assert!(
        started.elapsed() >= crate::auth::CODE_ANSWER_FLOOR,
        "the held ask was answered before the floor"
    );
    assert_eq!(secret, None, "{held}");
    assert_eq!(held, first);

    let (secret, body) = site
        .sends(&[("email", "ada@example.com"), ("one_time_code", &last.code)])
        .await;
    assert!(secret.is_some(), "the code mailed last was ended: {body}");
}

/// Typing somebody's address used to answer with that learner's session, and
/// to end the one they had.
#[tokio::test]
async fn typing_a_learner_s_address_does_not_sign_in_as_them() {
    let site = site().await;
    let ada = outside::sign_up(&site.ctx, "ada@example.com")
        .await
        .expect("a learner");
    let hers = outside::issue_session(&site.ctx, &ada.id)
        .await
        .expect("her session");

    let (secret, body) = site.sends(&[("email", "ada@example.com")]).await;

    assert_eq!(secret, None, "a stranger was handed a session: {body}");
    assert_eq!(
        site.opens(&hers).await.as_deref(),
        Some(ada.id.as_str()),
        "her own session ended"
    );
}

/// The page asks for the code, in the same words for a learner's address and
/// for one nobody has, and makes no learner of the second.
#[tokio::test]
async fn the_answer_does_not_say_whether_the_address_is_a_learner_s() {
    let site = site().await;
    outside::sign_up(&site.ctx, "ada@example.com")
        .await
        .expect("a learner");

    let mut pages = Vec::new();
    for email in ["ada@example.com", "eve@example.com"] {
        let started = std::time::Instant::now();
        let (secret, sent) = site.sends(&[("email", email)]).await;
        assert!(
            started.elapsed() >= crate::auth::CODE_ANSWER_FLOOR,
            "{email} was answered before the floor"
        );
        assert_eq!(secret, None, "{sent}");
        assert!(sent.contains("name=\"one_time_code\""), "{sent}");
        let (secret, wrong) = site
            .sends(&[("email", email), ("one_time_code", "not a code")])
            .await;
        assert_eq!(secret, None, "{wrong}");
        assert!(wrong.contains("wrong or has expired"), "{wrong}");
        pages.push((sent.replace(email, ""), wrong.replace(email, "")));
    }
    assert_eq!(pages[0], pages[1]);

    let mut response = site
        .handle
        .conn()
        .query("SELECT VALUE email FROM course_learner")
        .await
        .expect("the learners");
    let learners: Vec<String> = response.take(0).expect("the learners");
    assert_eq!(learners, vec!["ada@example.com".to_string()]);
}

/// The code that came back opens the session, and ends the one before it.
#[tokio::test]
async fn the_mailed_code_signs_in_and_only_then_ends_the_session_before() {
    let site = site().await;
    let ada = outside::sign_up(&site.ctx, "ada@example.com")
        .await
        .expect("a learner");
    let before = outside::issue_session(&site.ctx, &ada.id)
        .await
        .expect("a session");
    site.sends(&[("email", "ada@example.com")]).await;
    assert!(site.opens(&before).await.is_some(), "asking ended it");
    let code = outside::request_code(&site.ctx, "ada@example.com", None)
        .await
        .expect("a code")
        .expect("a code to mail");

    let (secret, body) = site
        .sends(&[("email", "ada@example.com"), ("one_time_code", &code.code)])
        .await;
    let secret = secret.unwrap_or_else(|| panic!("no session: {body}"));
    assert_eq!(site.opens(&secret).await, Some(ada.id));
    assert_eq!(site.opens(&before).await, None);
}

/// One caller asks and guesses twenty times in a quarter of an hour. The next
/// is refused before its code is read, and the workspace's own door, which
/// counts by itself, stays open to them.
#[tokio::test]
async fn a_caller_past_the_door_s_limit_is_refused_even_with_the_right_code() {
    let site = site().await;
    let guess = [("email", "ada@example.com"), ("one_time_code", "no")];
    for _ in 0..xlarge_platform::door::REFUSALS {
        let (_, body) = site.sends(&guess).await;
        assert!(body.contains("wrong or has expired"), "{body}");
    }
    let code = outside::request_code(&site.ctx, "ada@example.com", None)
        .await
        .expect("a code")
        .expect("a code to mail");
    let (secret, body) = site
        .sends(&[("email", "ada@example.com"), ("one_time_code", &code.code)])
        .await;
    assert_eq!(secret, None, "{body}");
    assert!(body.contains("Too many tries"), "{body}");
    assert!(
        !xlarge_platform::door::is_shut(&site.handle, "unknown", chrono::Utc::now())
            .await
            .expect("the door")
    );
}

/// A signed-in learner who is not enrolled in a free course joins it with one
/// button: the page shows the join form instead of the e-mail form, and the
/// post enrols them without mailing a code. A visitor still signs up with an
/// e-mail, and a priced course keeps its pay form.
#[tokio::test]
async fn a_signed_in_learner_joins_a_free_course_with_one_button() {
    let courses = courses().await;
    let site = &courses.site;
    assert_eq!(site.rows("course_payment").await, 0);
    assert_eq!(site.rows("course_learner_code").await, 0);

    let (status, visitor) = site.gets("/learn/fire-1", None).await;
    assert_eq!(status, 200, "{visitor}");
    assert!(visitor.contains("name=\"email\""), "{visitor}");
    assert!(!visitor.contains("Join the course"), "{visitor}");

    let (status, body) = site.gets("/learn/fire-1", Some(&courses.cookie)).await;
    assert_eq!(status, 200, "{body}");
    assert!(
        body.contains(
            "<form method=\"post\" action=\"/learn/FIRE-1\"><button>Join the course</button></form>"
        ),
        "{body}"
    );
    assert!(!body.contains("name=\"email\""), "{body}");
    assert!(!body.contains("Leave the building"), "{body}");

    let before = site.rows("course_payment").await;
    let (status, body) = site
        .posts("/learn/fire-1", Some(&courses.cookie), &[])
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        site.rows("course_payment").await,
        before + 1,
        "free course seat"
    );
    assert_eq!(site.rows("course_learner_code").await, 0, "no sign-in code");

    let (status, body) = site.gets("/learn/fire-1", Some(&courses.cookie)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Leave the building"), "{body}");
    assert!(!body.contains("Join the course"), "{body}");

    let (status, body) = site.gets("/learn/fire-2", Some(&courses.cookie)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("25.00 TRY"), "{body}");
    assert!(body.contains("name=\"provider\""), "{body}");
    assert!(!body.contains("Join the course"), "{body}");
}
