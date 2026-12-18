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
