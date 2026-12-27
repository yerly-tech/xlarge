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
    fixture.sells().await;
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

#[tokio::test]
async fn a_restored_erasure_reaches_personal_fields_and_the_report_once() {
    use xlarge_platform::{entitlement, erasure, event};
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let person = a_person_as_a_customer(&fixture, &owner).await;
    let id = person["id"].as_str().unwrap();
    let db = &fixture.db;
    let store = &fixture.files;
    let handle = db.tenant(&fixture.tenant).await.unwrap();
    let report = files::attach(
        &handle,
        store,
        &fixture.tenant,
        "owner",
        NewAttachment {
            name: "report.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF Ayse".to_vec(),
            about: Some("inspection:visit".into()),
            retention: Retention::Regulated,
        },
    )
    .await
    .unwrap();
    handle.conn().query(
        "CREATE custom_field:private SET kind = 'partner', key = 'contact', label = 'Contact', type = 'text', personal = true;
         CREATE custom_field:later SET kind = 'partner', key = 'note', label = 'Note', type = 'text';
         CREATE custom_field:ordinary SET kind = 'partner', key = 'zone', label = 'Zone', type = 'text';
         CREATE custom_value:customer SET kind = 'partner', record = $person,
             values = { contact: 'Ayse', note: 'Yilmaz', zone: 'North' };
         CREATE inspection_region:n SET name = 'North', name_key = 'north';
         CREATE inspection_scheme:s SET name = 'Safety', name_key = 'safety';
         CREATE inspection_template:t SET name = 'Lift', name_key = 'lift';
         CREATE inspection:visit SET code = 'V1', partner = type::record('partner', $person),
             item = 'Lift', region = inspection_region:n, scheme = inspection_scheme:s,
             template = inspection_template:t, planned_on = '2026-01-01',
             state = 'done', conclusion = 'Fit for use';
         CREATE inspection_report:issued SET inspection = inspection:visit, number = 'R1',
             revision = 0, file = $file, digest = 'digest', issued_by = app_user:owner,
             partner_name = 'Ayse', retention_state = 'active',
             purpose = 'Lift safety', retention_until = time::now() + 30d;")
        .bind(("person", id.to_owned())).bind(("file",report.id.clone()))
        .await.unwrap().check().unwrap();
    let script = call(
        &fixture,
        &owner,
        "scripts.propose",
        serde_json::json!({
            "name":"On erasure", "text":"1 + 1", "grants":""
        }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({
            "id":script["id"],"digest":script["digest"]
        }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "scripts.subscribe",
        serde_json::json!({
            "id":script["id"],"event":erasure::DONE
        }),
    )
    .await;
    async fn runs(handle: &xlarge_platform::db::Handle) -> Vec<String> {
        handle
            .conn()
            .query("SELECT VALUE ended FROM script_run")
            .await
            .unwrap()
            .take(0)
            .unwrap()
    }
    let before = tenant::export(db, store, "acme").await.unwrap();
    handle
        .conn()
        .query("UPDATE custom_field:later SET personal = true, version += 1")
        .await
        .unwrap()
        .check()
        .unwrap();
    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({"id":id,"reason":"asked"}),
    )
    .await;
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({"step":step,"decision":"approved"}),
    )
    .await;
    let pending = tenant::export(db, store, "acme").await.unwrap();
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;
    assert!(store.get(&report.key).await.is_err());
    assert_eq!(runs(&handle).await, ["ok"]);
    let log = call(&fixture, &owner, "erasure.log", serde_json::json!({})).await;
    let fields = log["rows"][0]["fields"].as_array().unwrap();
    assert_eq!(
        fields
            .iter()
            .filter(|field| *field == "custom_fields")
            .count(),
        1
    );
    assert!(
        !fields
            .iter()
            .any(|field| field.as_str().unwrap().starts_with("custom:"))
    );
    let original: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT * FROM erasure_log")
        .await
        .unwrap()
        .take(0)
        .unwrap();
    assert_eq!(original.len(), 1);
    for (key, dump) in [("older", &before), ("waiting", &pending)] {
        crate::restore(db, store, key, key, dump, "test")
            .await
            .unwrap();
        entitlement::revoke(db, key, "inspection").await.unwrap();
        let ctx = Ctx::system(db, store, key).await.unwrap();
        assert!(!ctx.may_use("inspection.erases_reports"));
        let back = ctx.handle();
        let restored = files::get(back, &report.id).await.unwrap();
        assert!(store.get(&restored.key).await.is_ok());
        let origin = tenant::origin(std::io::Cursor::new(dump.as_bytes())).unwrap();
        erasure::reapply(
            db,
            back,
            store,
            crate::modules::personal().unwrap(),
            "acme",
            origin.taken_at,
        )
        .await
        .unwrap();
        let mut rows = back
            .conn()
            .query(
                "SELECT * FROM erasure_log;
             SELECT VALUE payload.entry FROM _outbox WHERE name = 'erasure.done';
             SELECT values, version FROM ONLY custom_value:customer;
             SELECT VALUE last FROM ONLY erasure_counter:only;",
            )
            .await
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(rows.take::<Vec<serde_json::Value>>(0).unwrap(), original);
        let announcements: Vec<String> = rows.take(1).unwrap();
        assert_eq!(announcements.len(), 1);
        let entry = erasure::entry(back, &announcements[0])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(entry.record, id);
        assert_eq!(
            rows.take::<Option<serde_json::Value>>(2).unwrap().unwrap(),
            serde_json::json!({"values":{"zone":"North"},"version":2})
        );
        assert_eq!(rows.take::<Option<i64>>(3).unwrap(), Some(1));
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let mut listeners = crate::modules::subscribers();
        listeners.push(event::SubscriberDef {
            name: "inspection.count",
            event: erasure::DONE,
            summary: "Count deliveries even without a grant",
            handler: |_, _| {
                Box::pin(async {
                    CALLS.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                })
            },
        });
        for _ in 0..2 {
            let pass = event::drain(&ctx, back, &listeners, "test").await.unwrap();
            assert_eq!(pass.failed, 0);
        }
        // An ordinary event still pending in the takeout retains its subscribers.
        let expected = if key == "waiting" { vec!["ok"] } else { vec![] };
        assert_eq!(runs(back).await, expected, "{key}");
        assert_eq!(CALLS.swap(0, Ordering::Relaxed), 1);
        assert!(store.get(&restored.key).await.is_err());
        let state: Option<String> = back
            .conn()
            .query("SELECT VALUE retention_state FROM ONLY inspection_report:issued")
            .await
            .unwrap()
            .take(0)
            .unwrap();
        assert_eq!(state.as_deref(), Some("expired"));
    }
}

#[tokio::test]
async fn erasures_drain_before_and_after_restore_without_inspection() {
    use crate::walk_helpers::ready_with_modules;
    use xlarge_platform::event;
    let modules = ["partners".into(), "departments".into(), "employees".into()];
    let fixture = ready_with_modules(None, Some(&modules)).await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let employee = call(
        &fixture,
        &owner,
        "employees.create",
        serde_json::json!({"name":"Ada Lovelace"}),
    )
    .await;
    let db = &fixture.db;
    let store = &fixture.files;
    let dump = tenant::export(db, store, "acme").await.unwrap();
    for (kind, person) in [("partner", partner), ("employees", employee)] {
        call(
            &fixture,
            &owner,
            "erasure.ask",
            serde_json::json!({
                "id":person["id"], "kind":kind, "reason":"asked"
            }),
        )
        .await;
        let step = waiting_step(&fixture, &manager).await;
        call(
            &fixture,
            &manager,
            "approvals.decide",
            serde_json::json!({
                "step":step,"decision":"approved"
            }),
        )
        .await;
    }
    for key in ["acme", "restored"] {
        if key == "restored" {
            crate::restore(db, store, key, "Restored", &dump, "test")
                .await
                .unwrap();
        }
        let ctx = Ctx::system(db, store, key).await.unwrap();
        let handle = ctx.handle();
        let exists: Option<bool> = handle
            .conn()
            .query("RETURN schema::table::exists('inspection_report')")
            .await
            .unwrap()
            .take(0)
            .unwrap();
        assert_eq!(exists, Some(false), "{key}");
        let pending = event::pending(handle).await.unwrap();
        assert_eq!(
            pending.iter().filter(|e| e.name == "erasure.done").count(),
            2,
            "{key}"
        );
        let pass = event::drain(&ctx, handle, &crate::modules::subscribers(), "test")
            .await
            .unwrap();
        assert_eq!(
            (pass.failed, pass.abandoned, pass.waiting),
            (0, 0, 0),
            "{key}: {pass:?}"
        );
    }
}
