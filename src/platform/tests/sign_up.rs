//! Signing up for the hosted service (spec 084): the limits on new workspaces
//! hold when people sign up at once.
//!
//! A company domain gets three workspaces by itself. The check counts the
//! domain's rows and the write adds one; a read takes part in no conflict, so
//! eight sign-ups at once would each count two and each make the third. The
//! guard is the server's one `sign_up_turn` row, which every reservation
//! writes first in its own transaction (`sign_up::TAKE_TURN`): of two at once
//! one goes again and counts what the other wrote.

use xlarge_platform::db::Db;
use xlarge_platform::error::Result;
use xlarge_platform::sign_up::{self, Asked, Limits};
use xlarge_platform::tenant;

fn asked(n: usize, domain: &str) -> Asked {
    Asked {
        tenant: format!("beta_{n}"),
        email: format!("person{n}@{domain}"),
        domain: domain.into(),
        tax_number: "1234567890".into(),
        plans: false,
        free_mail: false,
        terms: "2026-10-12".into(),
    }
}

/// One address, three to a domain, the day's number, a name once: each said
/// before anything is written, and again when the place is taken.
#[tokio::test]
async fn a_sign_up_is_refused_past_its_address_its_domain_and_its_day() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let limits = Limits {
        per_day: 4,
        per_domain: 3,
    };
    let code = |result: Result<bool>| result.expect_err("refused").code;

    sign_up::reserve(&db, &asked(1, "beta.com.tr"), limits).await?;
    // The same address, whatever its case, for another name.
    let mut again = asked(2, "beta.com.tr");
    again.email = "PERSON1@beta.com.tr".into();
    assert_eq!(
        code(sign_up::could(&db, &again, limits).await),
        "sign_up.address_taken"
    );
    // The same name.
    let mut same_name = asked(9, "gamma.com");
    same_name.tenant = "beta_1".into();
    assert_eq!(
        code(sign_up::reserve(&db, &same_name, limits).await),
        "sign_up.name_taken"
    );
    // A name the registry holds.
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    same_name.tenant = "acme".into();
    assert_eq!(
        code(sign_up::could(&db, &same_name, limits).await),
        "sign_up.name_taken"
    );

    sign_up::reserve(&db, &asked(2, "beta.com.tr"), limits).await?;
    sign_up::reserve(&db, &asked(3, "beta.com.tr"), limits).await?;
    let refused = sign_up::reserve(&db, &asked(4, "beta.com.tr"), limits)
        .await
        .expect_err("a fourth for the domain");
    assert_eq!(refused.code, "sign_up.domain_full");
    assert_eq!(refused.params["most"], "3");

    sign_up::reserve(&db, &asked(5, "gamma.com"), limits).await?;
    assert_eq!(sign_up::today(&db).await?, 4);
    assert_eq!(
        code(sign_up::could(&db, &asked(6, "delta.com"), limits).await),
        "sign_up.day_full"
    );

    // A place given back is free again.
    sign_up::release(&db, "beta_5").await?;
    sign_up::could(&db, &asked(6, "delta.com"), limits).await?;
    assert_eq!(
        sign_up::terms_of(&db, "beta_1").await?.as_deref(),
        Some("2026-10-12")
    );
    Ok(())
}

/// Eight sign-ups for one domain at once, each with a session of its own and
/// a pause inside the reservation: the domain has three workspaces after
/// every round with the turn, and more than three in some round without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn eight_sign_ups_for_one_domain_at_once_make_no_more_than_its_three() -> Result<()> {
    let guarded = race(true).await?;
    assert_eq!(
        guarded, 0,
        "a domain had more than three workspaces in {guarded} rounds"
    );
    let unguarded = race(false).await?;
    assert!(
        unguarded > 0,
        "without the turn no round went wrong, so this race proves nothing about the turn"
    );
    Ok(())
}

/// Rounds of eight at once for one domain; the number that left it with more
/// than three.
async fn race(with_the_turn: bool) -> Result<usize> {
    const ROUNDS: usize = 6;
    const WRITERS: usize = 8;
    assert!(sign_up::RESERVE.starts_with(sign_up::TAKE_TURN));
    let body = if with_the_turn {
        sign_up::RESERVE.to_string()
    } else {
        sign_up::RESERVE.replacen(sign_up::TAKE_TURN, "", 1)
    };
    let paused = body.replacen("CREATE sign_up", "SLEEP 15ms; CREATE sign_up", 1);
    assert_ne!(paused, body, "no pause was put in");
    let mut broken = 0;
    for round in 0..ROUNDS {
        let db = Db::in_memory().await?;
        tenant::migrate(&db).await?;
        let platform = db.platform().await?;
        let domain = format!("round{round}.com");
        // A session each, opened before anybody starts: writers sharing one
        // are queued by the driver and never collide.
        let mut sessions = Vec::new();
        for _ in 0..WRITERS {
            sessions.push(platform.own_session().await?);
        }
        let start = std::sync::Arc::new(tokio::sync::Barrier::new(WRITERS));
        let mut writers = Vec::new();
        for (n, platform) in sessions.into_iter().enumerate() {
            let (paused, start, domain) = (paused.clone(), start.clone(), domain.clone());
            let now = db.clock().now();
            writers.push(tokio::spawn(async move {
                start.wait().await;
                // As `sign_up::reserve` binds it.
                let _ = platform
                    .guarded(paused)
                    .bind("tenant", format!("w{n}"))
                    .bind("address", format!("a_{n}"))
                    .bind("domain", domain)
                    .bind("terms", "2026-10-12")
                    .bind("now", now)
                    .bind("per_day", 100)
                    .bind("per_domain", 3)
                    .bind("free_mail", false)
                    .bind("plans", false)
                    .bind("tax_number", "1234567890")
                    .bind("tax_key", "test")
                    .run()
                    .await;
            }));
        }
        for writer in writers {
            writer.await.expect("a writer");
        }
        if sign_up::today(&db).await? > 3 {
            broken += 1;
        }
    }
    Ok(broken)
}

#[tokio::test]
async fn only_a_granted_trial_counts_and_shared_domains_have_no_cap() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let limits = Limits {
        per_day: 20,
        per_domain: 3,
    };
    let business = |n, domain: &str, tax: &str| Asked {
        plans: true,
        free_mail: domain == "gmail.com",
        tax_number: tax.into(),
        ..asked(n, domain)
    };
    let first = business(1, "firm.test", "De-12 34");
    let other = business(2, "gmail.com", "DE1234");
    assert!(sign_up::could(&db, &other, limits).await?);
    assert!(sign_up::reserve(&db, &first, limits).await?);
    let stored: Vec<String> = db
        .platform()
        .await?
        .conn()
        .query("SELECT VALUE tax_number FROM sign_up WHERE tenant = 'beta_1'")
        .await?
        .take(0)?;
    assert_eq!(stored, ["De-12 34"]);
    assert!(!sign_up::could(&db, &other, limits).await?);
    assert!(!sign_up::reserve(&db, &other, limits).await?);
    let same_domain = business(3, "firm.test", "DE5678");
    assert!(!sign_up::could(&db, &same_domain, limits).await?);
    assert!(!sign_up::reserve(&db, &same_domain, limits).await?);
    for n in 4..9 {
        let fresh = business(n, "gmail.com", &format!("VAT{n}"));
        assert!(sign_up::reserve(&db, &fresh, limits).await?);
    }
    sign_up::release(&db, &first.tenant).await?;
    assert!(sign_up::could(&db, &business(9, "firm.test", "DE1234"), limits).await?);
    Ok(())
}

#[tokio::test]
async fn a_trial_before_tax_numbers_still_counts_after_the_signup_is_swept() -> Result<()> {
    let db = Db::in_memory().await?;
    let platform = db.platform().await?;
    let previous = tenant::SCHEMA
        .lines()
        .filter(|line| !line.contains("tax_number ON sign_up"))
        .collect::<Vec<_>>()
        .join("\n");
    xlarge_platform::schema::apply(&platform, "platform", 20, &previous).await?;
    platform.conn().query(
        "CREATE sign_up SET tenant = 'old', domain = 'firm.test', address = 'old', terms = 'old', at = time::now();
         CREATE workspace_plan:old SET plan = 'standart', trial_started = '2026-10-01';"
    ).await?.check()?;
    tenant::migrate(&db).await?;
    platform
        .conn()
        .query("DELETE sign_up WHERE tenant = 'old'")
        .await?
        .check()?;
    let mut again = asked(1, "firm.test");
    again.plans = true;
    assert!(!sign_up::could(&db, &again, Limits::default()).await?);
    Ok(())
}
