//! Erasing a partner, keeping the personal fields out of the audit chain,
//! requiring a second person, and reapplying an erasure to a restored takeout.

use super::*;

/// Erasing a partner clears their personal fields, the address their
/// invoice was mailed to with them, and their ordinary files; their issued
/// invoice keeps the copy it made, a regulated file stays, the chain's rows
/// stay and still verify, and the log names the fields and never a value. A
/// copy of the entry is kept outside the workspace.
#[tokio::test]
async fn erasing_a_partner_clears_their_fields_and_files_and_keeps_what_the_law_keeps() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();

    // An invoice issued to them, which keeps its copy of who they were.
    let invoice = call(
        &fixture,
        &owner,
        "invoice.create",
        serde_json::json!({ "partner": id }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "invoice.add_line",
        serde_json::json!({ "id": invoice["id"], "description": "Analysis", "qty": "1",
                            "unitPrice": "100", "vatCode": "KDV20" }),
    )
    .await;
    let now = call(
        &fixture,
        &owner,
        "invoice.invoice",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "invoice.issue",
        serde_json::json!({ "id": invoice["id"], "version": now["version"] }),
    )
    .await;
    // Two files: an ordinary one, and a report kept by law.
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let attach = |retention| NewAttachment {
        name: "kimlik.pdf",
        content_type: "application/pdf",
        bytes: b"%PDF ayse".to_vec(),
        about: Some(format!("partner:{id}")),
        retention,
    };
    let ordinary = files::attach(
        &handle,
        &fixture.files,
        &fixture.tenant,
        "owner",
        attach(Retention::Ordinary),
    )
    .await
    .expect("a file");
    let regulated = files::attach(
        &handle,
        &fixture.files,
        &fixture.tenant,
        "owner",
        attach(Retention::Regulated),
    )
    .await
    .expect("a file");
    // The invoice mailed to them (spec 178): the address it went to is
    // kept beside it, and the mail waits in the outbox.
    let sent = call(
        &fixture,
        &owner,
        "invoice.send",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    assert_eq!(sent["address"], "ayse@example.com", "{sent}");
    let mailed = sent["mail"].as_str().expect("a mail").to_string();
    let chain_before = everything(&fixture, "audit").await;

    let asking = call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "partner");
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let erased = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(erased["name"], "Erased #1", "{erased}");
    for field in ["email", "phone", "address", "city", "taxNumber"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    assert_eq!(erased["code"], partner["code"], "the code is not theirs");

    let issued = call(
        &fixture,
        &owner,
        "invoice.invoice",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    assert_eq!(issued["customerName"], "Ayse Yilmaz", "{issued}");

    // Where their invoice went, and the address of the mail sent them.
    let marks = everything(&fixture, "invoice_sent").await;
    assert!(
        !marks.contains("ayse@example.com"),
        "the invoice's mark keeps the address: {marks}"
    );
    assert!(marks.contains(&mailed), "the mark itself went: {marks}");
    let mail = xlarge_platform::outgoing::get(&handle, &mailed)
        .await
        .expect("the mail stays, for the counts");
    assert_eq!(mail.address, None, "{mail:?}");

    // The chain is never rewritten: every row it had is still there, and it
    // still verifies.
    let chain_after = everything(&fixture, "audit").await;
    let before: Vec<serde_json::Value> = serde_json::from_str(&chain_before).expect("rows");
    for row in &before {
        assert!(
            chain_after.contains(row["hash"].as_str().expect("a hash")),
            "a chain row went: {row}"
        );
    }
    let verdict = xlarge_platform::audit::verify(&handle)
        .await
        .expect("a verdict");
    assert!(verdict.is_whole(), "{verdict:?}");

    // The log: which fields, never what they held.
    let log = call(&fixture, &owner, "erasure.log", serde_json::json!({})).await;
    let entries = log["rows"].as_array().expect("rows");
    assert_eq!(entries.len(), 1, "{log}");
    let entry = &entries[0];
    assert_eq!(entry["number"], 1);
    assert_eq!(entry["kind"], "partner");
    assert_eq!(entry["record"], id.as_str());
    assert_eq!(entry["reason"], "asked");
    assert_eq!(entry["controller"], "Acme");
    assert!(
        entry["fields"]
            .as_array()
            .expect("fields")
            .iter()
            .any(|field| field == "invoice_sent.address"),
        "{entry}"
    );
    let logged = everything(&fixture, "erasure_log").await;
    for value in [
        "Ayse",
        "ayse@example.com",
        "10000000146",
        // The whole number: four digits alone turn up in a hash or an id
        // now and then, and failed a save on 2026-10-14.
        "0532 000 00 00",
        "Gul Sokak",
        "Ankara",
    ] {
        assert!(!logged.contains(value), "the log holds {value:?}: {logged}");
    }

    // The sweep that follows: the ordinary file is gone from the store and
    // from its rows; the regulated one stays; the entry is copied out.
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;
    assert!(
        fixture.files.get(&ordinary.key).await.is_err(),
        "the ordinary file's bytes are still there"
    );
    assert!(files::get(&handle, &ordinary.id).await.is_err());
    assert!(fixture.files.get(&regulated.key).await.is_ok());
    let kept = files::about(&handle, &format!("partner:{id}"))
        .await
        .expect("files");
    assert_eq!(
        kept.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
        vec![regulated.id.as_str()]
    );
    let platform = fixture.db.platform().await.expect("the platform");
    let mut response = platform
        .conn()
        .query("SELECT VALUE record FROM erasure_copy WHERE tenant = 'acme'")
        .await
        .expect("a read");
    let copied: Vec<String> = response.take(0).expect("rows");
    assert_eq!(copied, vec![id.clone()]);

    // And once is enough: asking again is refused by name.
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "erasure.already_erased");
}

/// A partner's name, tax number and contact never reach the audit chain:
/// the chain is never rewritten, so a value written there could never be
/// erased (decided in spec 030). It records that a field was
/// set or changed, and its history still shows every write.
#[tokio::test]
async fn a_partners_personal_fields_never_reach_the_chain() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();
    call(
        &fixture,
        &owner,
        "partners.update",
        serde_json::json!({ "id": id, "version": partner["version"],
                            "name": "Ayse Kaya", "email": "ayse.kaya@example.com" }),
    )
    .await;
    let read = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "partners.archive",
        serde_json::json!({ "id": id, "version": read["version"] }),
    )
    .await;

    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT * FROM audit WHERE string::starts_with(action, 'partners.')")
        .await
        .expect("a read");
    let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
    assert!(
        rows.len() >= 3,
        "every write is still in the chain: {rows:?}"
    );
    let chain = serde_json::to_string(&rows).expect("text");
    for value in [
        "Ayse",
        "Yilmaz",
        "Kaya",
        "10000000146",
        "example.com",
        "0532 000 00 00",
        "Gul Sokak",
        "Ankara",
    ] {
        assert!(!chain.contains(value), "the chain holds {value:?}: {chain}");
    }
    assert!(
        chain.contains(xlarge_platform::registry::PERSONAL),
        "it says a personal field was there: {chain}"
    );

    let history = call(
        &fixture,
        &owner,
        "audit.history",
        serde_json::json!({ "id": id, "kind": "partner" }),
    )
    .await;
    // Every write, and the owner's look at the card that showed the tax
    // number (spec 023); the update says which fields moved, the archive
    // that none of the personal ones did.
    let rows = history["rows"].as_array().expect("rows");
    let of = |action: &str| {
        rows.iter()
            .find(|row| row["action"] == action)
            .unwrap_or_else(|| panic!("no {action} in {history}"))["changed"]
            .clone()
    };
    assert_eq!(
        of("partners.update"),
        serde_json::json!(["partners.field.email", "partners.field.name"]),
        "{history}"
    );
    assert_eq!(
        of("partners.archive"),
        serde_json::json!(["archived"]),
        "{history}"
    );
}

/// Nothing changes without a second person's yes: a workspace with nobody
/// else to decide cannot ask at all, the one who asked cannot decide, a
/// refusal changes nothing, and an account is not erased this way.
#[tokio::test]
async fn nothing_changes_without_a_second_person_and_the_asker_never_decides() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();

    // Alone, the owner has nobody to say yes.
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "approvals.nobody_could_decide_this");

    let manager = fixture.joins(Role::Manager).await;
    // Only the owner asks: the company decides an erasure.
    let (_, code) = refused(
        &fixture,
        &manager,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "action.not_allowed");

    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "erasure.already_asked");
    let unchanged = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(unchanged["name"], "Ayse Yilmaz", "asked is not erased");

    // The owner sees the request, and cannot decide it.
    let step = waiting_step(&fixture, &manager).await;
    let (_, code) = refused(
        &fixture,
        &owner,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;
    assert!(code.starts_with("approvals."), "{code}");

    // Refused, nothing changes and nothing is logged.
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "rejected" }),
    )
    .await;
    let unchanged = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(unchanged["name"], "Ayse Yilmaz");
    assert_eq!(unchanged["email"], "ayse@example.com");
    let log = call(&fixture, &owner, "erasure.log", serde_json::json!({})).await;
    assert!(log["rows"].as_array().expect("rows").is_empty(), "{log}");
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"][0]["state"], "rejected", "{requests}");

    // An account is deleted by its own person (spec 014), not here.
    let people = call(
        &fixture,
        &owner,
        "identity.list",
        serde_json::json!({ "limit": 200 }),
    )
    .await;
    let account = people["rows"][0]["id"].clone();
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": account, "kind": "app_user", "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "erasure.erased_another_way");
}

/// A takeout taken before an erasure comes back with the erasure put back
/// before anybody can sign in: the fields, the files and the log entry.
#[tokio::test]
async fn a_takeout_from_before_an_erasure_comes_back_with_it_reapplied() {
    restore_after_erasure(false).await;
}

#[tokio::test]
async fn erasure_survives_a_store_move() {
    restore_after_erasure(true).await;
}

async fn restore_after_erasure(moving: bool) {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    files::attach(
        &handle,
        &fixture.files,
        &fixture.tenant,
        "owner",
        NewAttachment {
            name: "kimlik.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF ayse".to_vec(),
            about: Some(format!("partner:{id}")),
            retention: Retention::Ordinary,
        },
    )
    .await
    .expect("a file");

    let takeout = xlarge_platform::tenant::export(&fixture.db, &fixture.files, "acme")
        .await
        .expect("a takeout");

    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;

    let new_db;
    let new_files;
    let (db, files) = if moving {
        new_db = xlarge_platform::db::Db::in_memory()
            .await
            .expect("empty store");
        new_files = xlarge_platform::files::Store::in_memory();
        let current = xlarge_platform::tenant::export(&fixture.db, &fixture.files, "acme")
            .await
            .expect("current");
        crate::restore(&new_db, &new_files, "acme", "Acme", &current, "move")
            .await
            .expect("move");
        // The move carries the platform ledger independently of the
        // untrusted takeout. Use the same statements as both Harbor paths.
        const READ_ERASURES: &str = include_str!("../../../../harbor/src/erasure_read.surql");
        const WRITE_ERASURES: &str = include_str!("../../../../harbor/src/erasure_write.surql");
        let source = fixture.db.platform().await.unwrap();
        let copies: Vec<serde_json::Value> = source
            .conn()
            .query(READ_ERASURES)
            .await
            .unwrap()
            .take(0)
            .unwrap();
        assert_eq!(copies.len(), 1);
        let target = new_db.platform().await.unwrap();
        target
            .conn()
            .query(WRITE_ERASURES)
            .bind(("copies", copies.clone()))
            .await
            .unwrap()
            .check()
            .unwrap();
        let verified: Vec<serde_json::Value> = target
            .conn()
            .query(READ_ERASURES)
            .await
            .unwrap()
            .take(0)
            .unwrap();
        assert_eq!(verified, copies);
        (&new_db, &new_files)
    } else {
        (&fixture.db, &fixture.files)
    };
    let (restored, _) = crate::restore(db, files, "acme_back", "Acme (back)", &takeout, "a test")
        .await
        .expect("a restore");
    assert_eq!(restored.state, "active");
    let back = db
        .tenant(&xlarge_platform::db::TenantId::parse("acme_back").expect("a key"))
        .await
        .expect("a handle");
    let mut response = back
        .conn()
        .query(
            "SELECT name, email, tax_number FROM ONLY type::record('partner', $id);
             SELECT VALUE number FROM erasure_log;
             SELECT VALUE key FROM attachment;
             SELECT VALUE last FROM ONLY erasure_counter:only;",
        )
        .bind(("id", id.clone()))
        .await
        .expect("a read");
    let row: Option<serde_json::Value> = response.take(0).expect("the partner");
    let row = row.expect("the partner came back");
    assert_eq!(row["name"], "Erased #1", "{row}");
    assert!(
        row.get("email").is_none_or(serde_json::Value::is_null),
        "{row}"
    );
    assert!(
        row.get("tax_number").is_none_or(serde_json::Value::is_null),
        "{row}"
    );
    let numbers: Vec<i64> = response.take(1).expect("the log");
    assert_eq!(numbers, vec![1], "the log entry came back with it");
    let keys: Vec<String> = response.take(2).expect("files");
    assert!(keys.is_empty(), "the file came back: {keys:?}");
    let last: Option<i64> = response.take(3).expect("the counter");
    assert_eq!(last, Some(1), "the next erasure is #2");
}
