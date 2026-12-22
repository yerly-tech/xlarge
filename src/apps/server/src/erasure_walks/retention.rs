//! The monthly retention job: it asks once for what is past its time and
//! erases nothing itself.

use super::*;

/// The monthly job opens one request for what is past its time, and nothing
/// when nothing is. It erases nothing itself.
#[tokio::test]
async fn the_monthly_job_asks_once_for_what_is_past_its_time() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    fixture.joins(Role::Manager).await;
    let catalog = crate::modules::personal().expect("the catalog");
    let job = |days_ahead: i64| {
        let db = fixture
            .db
            .clone()
            .with_clock(xlarge_platform::clock::Clock::days_ahead(days_ahead));
        let files = fixture.files.clone();
        async move {
            let ctx = xlarge_platform::context::Ctx::system(&db, &files, "acme")
                .await
                .expect("the machine");
            xlarge_platform::erasure::due(&ctx, catalog)
                .await
                .expect("a run")
        }
    };

    // Somebody who left three years ago, somebody who left last month, and a
    // partner nobody has touched since today.
    let left = async |name: &str, on: String| {
        let card = call(
            &fixture,
            &owner,
            "employees.create",
            serde_json::json!({ "name": name, "hiredAt": "2015-01-05" }),
        )
        .await;
        call(
            &fixture,
            &owner,
            "employees.leave",
            serde_json::json!({ "id": card["id"], "version": card["version"], "leftAt": on }),
        )
        .await;
        card["id"].as_str().expect("a card").to_string()
    };
    let today = chrono::Utc::now().date_naive();
    let ago = |months: u32| {
        (today - chrono::Months::new(months))
            .format("%Y-%m-%d")
            .to_string()
    };
    let gone = left("Mehmet Kaya", ago(36)).await;
    left("Zeynep Demir", ago(1)).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;

    // At ten years, nobody is past their time.
    let nothing = job(0).await;
    assert_eq!(nothing.request, None, "{nothing:?}");
    assert_eq!(nothing.records, 0);

    // At two years for those who left, the one who left three years ago is.
    call(
        &fixture,
        &owner,
        "erasure.set_retention",
        serde_json::json!({ "kind": "employees", "years": 2 }),
    )
    .await;
    let found = job(0).await;
    assert_eq!(found.records, 1, "{found:?}");
    let request = found.request.expect("a request");
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"][0]["id"], request.as_str(), "{requests}");
    assert_eq!(requests["rows"][0]["reason"], "retention");
    assert_eq!(
        requests["rows"][0]["about"],
        format!("employees:{gone}").as_str()
    );

    // Asked once: the next month asks nothing more, and erased nothing.
    let again = job(0).await;
    assert_eq!(again.request, None, "{again:?}");
    let card = call(
        &fixture,
        &owner,
        "employees.get",
        serde_json::json!({ "id": gone }),
    )
    .await;
    assert_eq!(
        card["name"], "Mehmet Kaya",
        "the job erases nothing by itself"
    );

    // Eleven years on: the customer has had no movement for ten, the one who
    // left last month has been gone for two, and the company's own partner
    // (spec 189) has not changed since it was written. One request, for all
    // three, and nothing for whoever is already asked for.
    let later = job(11 * 366).await;
    assert_eq!(later.records, 3, "{later:?}");
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"][0]["records"], 3, "{requests}");
    assert!(requests["rows"][0]["about"].is_null(), "{requests}");
    let _ = partner;
}

// Give new customers an old last edit without ageing today's invoices.
async fn old_customers(fixture: &Fixture) {
    server(fixture).await.conn().query(
        "DEFINE FIELD OVERWRITE updated_at ON partner TYPE datetime VALUE d'2000-01-01T00:00:00Z';"
    ).await.expect("backdate").check().expect("customer dates");
}

async fn monthly_run(fixture: &Fixture) -> Option<String> {
    use xlarge_platform::jobs;
    let ctx = Ctx::system(&fixture.db, &fixture.files, fixture.tenant.as_str())
        .await
        .expect("machine");
    jobs::run_now(ctx.handle(), "erasure.due")
        .await
        .expect("schedule retention");
    jobs::tick(
        &ctx,
        &crate::modules::registry().expect("registry"),
        "UTC",
        "runner",
    )
    .await
    .expect("one pass");
    let job = jobs::get(ctx.handle(), "erasure.due")
        .await
        .expect("jobs")
        .expect("monthly job");
    assert_eq!(job.runs, 1);
    job.last_error
}

#[tokio::test]
async fn retention_with_only_partners_asks_for_a_customer_without_invoices() {
    let fixture = crate::walk_helpers::ready_with_modules(None, Some(&["partners".into()])).await;
    let owner = fixture.owner().await;
    fixture.joins(Role::Manager).await;
    old_customers(&fixture).await;
    a_person_as_a_customer(&fixture, &owner).await;
    let error = monthly_run(&fixture).await;
    let due = call(&fixture, &owner, "erasure.due", serde_json::json!({})).await;
    assert_eq!(error, None);
    assert_eq!(due["records"], 0, "already requested");
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"][0]["records"], 1);
}

#[tokio::test]
async fn retention_refuses_a_missing_applied_candidate_table() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    server(&fixture)
        .await
        .conn()
        .query("REMOVE TABLE employees")
        .await
        .expect("remove")
        .check()
        .expect("employees");
    assert_missing_table(&fixture, &owner).await;
}

async fn assert_missing_table(fixture: &Fixture, owner: &str) {
    let error = monthly_run(fixture).await;
    let refusal = refused(fixture, owner, "erasure.due", serde_json::json!({})).await;
    assert_eq!(refusal, (500, "erasure.missing_table".into()));
    assert_eq!(error.as_deref(), Some("erasure.missing_table"));
    let requests = call(fixture, owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"], serde_json::json!([]));
}

#[tokio::test]
async fn a_recent_invoice_keeps_an_old_customer() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    fixture.joins(Role::Manager).await;
    old_customers(&fixture).await;
    crate::gate_walks::issued_invoice(&fixture, &owner).await;
    let other = call(
        &fixture,
        &owner,
        "partners.create",
        serde_json::json!({"name":"Other","kind":"customer"}),
    )
    .await;
    let due = call(&fixture, &owner, "erasure.due", serde_json::json!({})).await;
    assert_eq!(due["records"], 1);
    assert_eq!(monthly_run(&fixture).await, None);
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"].as_array().expect("requests").len(), 1);
    assert_eq!(
        requests["rows"][0]["about"],
        format!("partner:{}", other["id"].as_str().expect("partner"))
    );
}

#[tokio::test]
async fn a_missing_applied_invoice_table_cannot_release_an_old_customer() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    fixture.joins(Role::Manager).await;
    old_customers(&fixture).await;
    crate::gate_walks::issued_invoice(&fixture, &owner).await;
    server(&fixture)
        .await
        .conn()
        .query("REMOVE TABLE invoice")
        .await
        .expect("remove")
        .check()
        .expect("invoice");
    assert_missing_table(&fixture, &owner).await;
}
