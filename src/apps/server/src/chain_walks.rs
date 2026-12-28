//! The walks of what the chain holds and what it never does, and the log (they lived in `http.rs` until spec 087).
#![cfg(test)]

use crate::walk_helpers::*;

#[tokio::test]
async fn a_draft_invoices_history_says_what_changed() -> xlarge_platform::error::Result<()> {
    use serde_json::json;
    use xlarge_platform::{audit, context::Ctx};

    let server = ready().await;
    let owner = server.owner().await;
    server.sells().await;
    let ctx = Ctx::open(&server.db, &server.files, server.tenant.as_str(), &owner).await?;
    let registry = crate::modules::registry()?;
    let call = |action: &'static str, input| registry.call(&ctx, action, input);
    let customer = call(
        "partners.create",
        json!({ "name": "Acme", "kind": "customer", "taxNumber": "1234567890",
                "city": "Ankara", "address": "Gul Sokak 3" }),
    )
    .await?;
    let draft = call(
        "invoice.create",
        json!({ "partner": customer["id"], "note": "First", "paymentDays": 7 }),
    )
    .await?;
    let id = &draft["id"];
    let edit =
        json!({ "id": id, "version": draft["version"], "note": "Revised", "paymentDays": 14 });
    call("invoice.update", edit.clone()).await?;
    let stale = call("invoice.update", edit).await.unwrap_err();
    assert_eq!(stale.code, "invoice.stale");

    call(
        "invoice.add_line",
        json!({ "id": id, "description": "Analysis", "qty": "1",
                "unitPrice": "100", "vatCode": "KDV20" }),
    )
    .await?;
    let now = call("invoice.invoice", json!({ "id": id })).await?;
    let issued = call(
        "invoice.issue",
        json!({ "id": id, "version": now["version"] }),
    )
    .await?;
    let frozen = call(
        "invoice.update",
        json!({ "id": id, "version": issued["version"], "note": "Too late" }),
    )
    .await
    .unwrap_err();
    assert_eq!(frozen.code, "invoice.frozen");

    let entries = audit::all(ctx.handle()).await?;
    let mut updates = entries
        .iter()
        .filter(|entry| entry.action == "invoice.update");
    let entry = updates.next().expect("the draft edit");
    assert!(updates.next().is_none(), "refused edits leave no entry");
    let before = entry.before.as_ref().expect("the draft before the edit");
    assert_eq!(before["note"], "First");
    assert_eq!(before["paymentDays"], 7);
    assert_eq!(before["dueOn"], draft["dueOn"]);
    assert_eq!(
        audit::changed(Some(before), entry.after.as_ref()),
        ["dueOn", "note", "paymentDays", "version"]
    );

    let history = call("audit.history", json!({ "kind": "invoice", "id": id })).await?;
    let update = history["rows"]
        .as_array()
        .expect("history rows")
        .iter()
        .find(|row| row["action"] == "invoice.update")
        .expect("the edit in the invoice's history");
    assert_eq!(
        update["changed"],
        json!([
            "invoice.field.due_on",
            "invoice.field.note",
            "invoice.field.payment_days"
        ])
    );
    Ok(())
}

#[tokio::test]
async fn a_drafts_autopost_history_names_its_fields() -> xlarge_platform::error::Result<()> {
    use serde_json::json;
    use xlarge_platform::context::Ctx;

    let server = ready().await;
    let owner = server.owner().await;
    let ctx = Ctx::open(&server.db, &server.files, server.tenant.as_str(), &owner).await?;
    let registry = crate::modules::registry()?;
    let call = |action: &'static str, input| registry.call(&ctx, action, input);
    let customer = call(
        "partners.create",
        json!({ "name": "Acme", "kind": "customer", "taxNumber": "1234567890",
                "city": "Ankara", "address": "Gul Sokak 3" }),
    )
    .await?;
    let draft = call(
        "invoice.create",
        json!({ "partner": customer["id"], "note": "First", "paymentDays": 7 }),
    )
    .await?;
    let id = &draft["id"];
    call(
        "invoice.set_autopost",
        json!({ "id": id, "version": draft["version"], "autoPost": "at_date",
                "postOn": "2027-02-01" }),
    )
    .await?;

    let history = call("audit.history", json!({ "kind": "invoice", "id": id })).await?;
    let autopost = history["rows"]
        .as_array()
        .expect("history rows")
        .iter()
        .find(|row| row["action"] == "invoice.set_autopost")
        .expect("the autopost change in the invoice's history");
    assert_eq!(
        autopost["changed"],
        json!(["invoice.field.auto_post", "invoice.field.post_on"])
    );
    for language in ["tr", "en", "de"] {
        let words = crate::modules::dictionary(language)?;
        for field in ["invoice.field.auto_post", "invoice.field.post_on"] {
            assert!(
                words
                    .get(field)
                    .and_then(serde_json::Value::as_str)
                    .is_some(),
                "{language} has no word for {field}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn every_write_that_arrives_over_http_is_in_the_chain() {
    let server = ready().await;
    let token = server.owner().await;

    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "partners.create",
                "context": { "name": "Globex" }
            }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    let created: Vec<_> = entries
        .iter()
        .filter(|entry| entry.action == "partners.create")
        .collect();
    assert_eq!(created.len(), 1);
    // By the account alone (spec 029); the account says the address.
    assert_eq!(created[0].actor_email, "");
    assert_eq!(
        xlarge_platform::identity::get_by_id(&handle, &created[0].actor)
            .await
            .expect("the account")
            .email,
        "owner@example.com"
    );
    // What it was made with, as the write answered — but a partner's name
    // is a person's for a sole trader, and the chain never holds it, only
    // that one was there (spec 030).
    assert_eq!(
        created[0].after.as_ref().expect("after")["name"],
        xlarge_platform::registry::PERSONAL
    );
    assert_eq!(
        created[0].after.as_ref().expect("after")["kind"],
        "customer"
    );
    assert!(
        xlarge_platform::audit::verify(&handle)
            .await
            .expect("a verdict")
            .is_whole()
    );
}

/// Coming in, being turned away, asking for a code and leaving are writes,
/// and none of them reaches `Registry::call`, which is where every other
/// write records itself. The audit locked an owner out of their own
/// workspace with six wrong passwords and the chain said nothing had
/// happened, while the same act from the command line left an entry.
#[tokio::test]
async fn every_way_in_and_out_of_the_door_is_in_the_chain() {
    let server = ready().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let door = |email: &str, password: &str| {
        serde_json::json!({
            "surfaceId": "auth.sign-in",
            "action": "auth.sign_in",
            "context": { "email": email, "password": password }
        })
    };
    let ask = |email: &str| {
        serde_json::json!({
            "surfaceId": "auth.sign-in-with-code",
            "action": "auth.request_code",
            "context": { "email": email }
        })
    };

    // In, and out again.
    let token = server.owner().await;
    let (status, body) = server
        .post(server.action("auth.sign_out"), Some(&token))
        .await;
    assert_eq!(status, 200, "{body}");

    // A way in, asked for by a stranger: once for somebody who is here, and
    // once for an address nobody has — the same answer, and neither sooner
    // than the floor, so the clock does not say which address is real.
    for email in ["owner@example.com", "nobody@example.com"] {
        let started = std::time::Instant::now();
        let (status, body) = server.post(ask(email), None).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["sent"], true, "{body}");
        assert!(
            started.elapsed() >= crate::auth::CODE_ANSWER_FLOOR,
            "{email} was answered before the floor"
        );
    }

    // Five wrong guesses lock the account, and the right password is then
    // refused too. Every one of them is an attempt on somebody's workspace.
    for _ in 0..identity::MAX_FAILED_SIGN_INS {
        let (status, body) = server
            .post(door("owner@example.com", "not the password"), None)
            .await;
        assert_eq!(status, 401, "{body}");
    }
    let (status, body) = server
        .post(door("owner@example.com", &server.password), None)
        .await;
    assert_eq!(status, 401, "the account is locked by now: {body}");

    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    let of = |action: &str| -> Vec<&xlarge_platform::audit::Entry> {
        entries
            .iter()
            .filter(|entry| entry.action == action)
            .collect()
    };

    let came_in = of("auth.signed_in");
    assert_eq!(came_in.len(), 1, "{entries:?}");
    let owner = identity::get_user(&handle, "owner@example.com")
        .await
        .expect("the owner");
    assert_eq!(came_in[0].actor, owner.id);
    assert_eq!(
        came_in[0].input.as_ref().expect("input")["with"],
        "password"
    );

    let left = of("auth.signed_out");
    assert_eq!(left.len(), 1, "{entries:?}");
    assert_eq!(left[0].actor, owner.id);

    // A code handed out says to which account, by its id (spec 014); an
    // address nobody has says nothing at all, which is what the door itself
    // answers.
    let issued = of("auth.code_issued");
    assert_eq!(issued.len(), 1, "{entries:?}");
    assert_eq!(
        issued[0].input.as_ref().expect("input")["account"],
        owner.id.as_str()
    );

    // The lockout itself, once and named: reading "somebody is shut out of
    // their own workspace" out of five refusals in a row is work the chain
    // should not leave to whoever is looking.
    let shut_out = of("auth.locked_out");
    assert_eq!(shut_out.len(), 1, "{entries:?}");
    assert_eq!(shut_out[0].actor, "system");
    let said = shut_out[0].input.as_ref().expect("input");
    assert_eq!(said["account"], owner.id.as_str());
    assert_eq!(said["minutes"], identity::LOCKOUT_MINUTES);

    let refused = of("auth.sign_in_refused");
    assert_eq!(
        refused.len(),
        usize::try_from(identity::MAX_FAILED_SIGN_INS).expect("a count") + 1,
        "every attempt, the locked-out one included: {entries:?}"
    );
    let typed = identity::pseudonym(&handle, "owner@example.com")
        .await
        .expect("a pseudonym");
    for entry in &refused {
        // Who was at the keyboard is what a refused sign-in does not
        // establish, so the machine is named, and what was typed stands as
        // the workspace's pseudonym of it (spec 014, the company's C2).
        assert_eq!(entry.actor, "system");
        assert_eq!(
            entry.input.as_ref().expect("input")["address"],
            typed.as_str()
        );
    }

    // No address anywhere in what the door wrote: the chain cannot forget,
    // and the only address on it is the actor's own, for what they did.
    for entry in entries
        .iter()
        .filter(|entry| entry.action.starts_with("auth."))
    {
        let said = serde_json::to_string(&entry.input).expect("an input as text");
        assert!(!said.contains('@'), "an address reached the chain: {said}");
    }

    // Never a password, never a code, in a table that cannot be edited.
    let whole = serde_json::to_string(&entries).expect("the chain as text");
    assert!(
        !whole.contains(&server.password),
        "a password reached the chain"
    );
    assert!(
        xlarge_platform::audit::verify(&handle)
            .await
            .expect("a verdict")
            .is_whole()
    );
}

/// A six-digit code is a working key to somebody's workspace for ten
/// minutes, and a log is read by operators, shipped in bundles and gathered
/// by whatever collects container output. The delivery adapter that writes
/// one out is gated twice — a development build, and a variable somebody
/// set on purpose — so running the product does not mint credentials into a
/// file.
#[tokio::test]
async fn a_live_sign_in_code_is_not_written_to_the_log() {
    use tracing_subscriber::layer::SubscriberExt;

    let server = ready().await;
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let listening = xlarge_platform::test_support::log::listen(
        tracing_subscriber::registry().with(Written(written.clone())),
    );

    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "auth.sign-in-with-code",
                "action": "auth.request_code",
                "context": { "email": "owner@example.com" }
            }),
            None,
        )
        .await;
    drop(listening);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["sent"], true, "{body}");

    let written = written.lock().expect("the lines").clone();
    for (name, value) in &written {
        let value = value.trim_matches('"');
        assert!(
            name != "code",
            "a field named `code` was logged: {written:?}"
        );
        assert!(
            !(value.len() == 6 && value.chars().all(|c| c.is_ascii_digit())),
            "something six digits long was logged, which is what a code is: {name}={value}"
        );
    }
    // And a code really was made, so the lines above are the lines of this
    // path rather than of a request that did nothing.
    assert!(
        written
            .iter()
            .any(|(name, value)| name == "message" && value.contains("a sign-in code was made")),
        "the line that stands in for delivery was not written: {written:?}"
    );
}

/// A stranger turned away at the door stops growing the chain.
///
/// Every refused sign-in is an entry in the audit chain, and somebody who
/// typed a new address each time never met the lockout, which counts one
/// account's wrong passwords: the chain grew by one entry per request, and
/// the server checked a password for each.
#[tokio::test]
async fn a_stranger_turned_away_at_the_door_stops_growing_the_chain() {
    use xlarge_platform::door::REFUSALS;
    let server = ready().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let chain = || async {
        let counted: Option<i64> = handle
            .conn()
            .query("RETURN count(SELECT id FROM audit)")
            .await
            .expect("the chain")
            .take(0)
            .expect("a count");
        counted.unwrap_or(0)
    };
    let before = chain().await;

    let knocks = REFUSALS + 10;
    let (mut refused, mut shut) = (0, 0);
    for n in 0..knocks {
        let (status, answer) = server
            .post_from(
                "203.0.113.7",
                serde_json::json!({ "surfaceId": "", "action": "auth.sign_in", "context": {
                    "email": format!("nobody{n}@example.com"), "password": "not it" } }),
            )
            .await;
        if status == 429 {
            assert_eq!(answer["code"], "auth.too_many_attempts", "{answer}");
            shut += 1;
        } else {
            assert_ne!(status, 200, "{answer}");
            refused += 1;
        }
    }
    assert_eq!((refused, shut), (REFUSALS, 10));
    assert_eq!(
        chain().await - before,
        REFUSALS,
        "an entry for each refusal up to the limit, and none after it"
    );

    // A code asked for from there is shut out too: it is a way in.
    let (status, _) = server
        .post_from(
            "203.0.113.7",
            serde_json::json!({ "surfaceId": "", "action": "auth.request_code",
                                "context": { "email": "owner@example.com" } }),
        )
        .await;
    assert_eq!(status, 429);

    // Somebody else, at another address, is let in as before.
    let (status, answer) = server
        .post_from(
            "198.51.100.2",
            serde_json::json!({ "surfaceId": "", "action": "auth.sign_in", "context": {
                "email": "owner@example.com", "password": server.password } }),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
}

#[tokio::test]
async fn a_password_set_through_the_product_is_nowhere_in_the_audit_chain() {
    let server = ready().await;
    let owner = server.owner().await;
    server.joins(Role::Staff).await;

    let secret = "the one nobody should ever read back";
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "identity.set_password",
                "context": { "email": "staff@example.com", "password": secret }
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    let entry = entries
        .iter()
        .find(|entry| entry.action == "identity.set_password")
        .expect("the change is recorded");
    let everything = serde_json::to_string(&entries).expect("json");
    assert!(
        !everything.contains(secret),
        "a password is in the append-only chain"
    );
    assert_eq!(
        entry.input.as_ref().expect("what was asked")["password"],
        "[redacted]",
        "the record says a password was set, and not what to"
    );
    assert!(
        xlarge_platform::audit::verify(&handle)
            .await
            .expect("verdict")
            .is_whole()
    );
}

/// The workspace's whole audit log is the owner's and the managers'; a
/// record's history is for whoever may read the record (spec 008, decided
/// 2026-09-29). Each side of that line is here.
#[tokio::test]
async fn the_audit_log_is_the_managers_and_a_records_history_its_readers() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, partner) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "partners.create",
                                "context": { "name": "Acme Kimya" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{partner}");

    // The log: the owner and a manager read it, and it says who did what
    // to which record, in words where a module wrote some.
    let manager = server.joins(Role::Manager).await;
    for token in [&owner, &manager] {
        let (status, log) = server.post(server.action("audit.list"), Some(token)).await;
        assert_eq!(status, 200, "{log}");
        let created = log["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["action"] == "partners.create")
            .cloned()
            .expect("the partner's creation is in the log");
        assert_eq!(created["subjectKind"], "partner", "{created}");
        assert_eq!(created["subjectId"], partner["id"], "{created}");
        assert_eq!(created["what"], "audit.action.partners.create", "{created}");
        assert_eq!(created["actor"], "owner@example.com", "{created}");
    }
    // Nobody else, and the menu does not offer it to them.
    for role in [Role::Operator, Role::Accountant, Role::Staff] {
        let token = server.joins(role).await;
        let (status, body) = server.post(server.action("audit.list"), Some(&token)).await;
        assert_eq!(status, 403, "{role}: {body}");
        let (status, body) = server
            .post(server.action("screen:audit.log"), Some(&token))
            .await;
        assert_eq!(status, 403, "{role}: {body}");
        let (_, described) = server
            .post(server.action("shell.describe"), Some(&token))
            .await;
        assert!(
            !described["nav"].to_string().contains("audit.log"),
            "{role} was offered the audit log"
        );
    }
    let (_, described) = server
        .post(server.action("shell.describe"), Some(&manager))
        .await;
    assert!(described["nav"].to_string().contains("audit.log"));
    let (status, screen) = server
        .post(server.action("screen:audit.log"), Some(&manager))
        .await;
    assert_eq!(status, 200, "{screen}");

    // A record's history: anybody who may read partners reads the
    // partner's, staff included.
    let history = |kind: &str| {
        serde_json::json!({ "surfaceId": "", "action": "audit.history",
                            "context": { "kind": kind, "id": partner["id"] } })
    };
    let staff = server.joins_as("reader@example.com", Role::Staff).await;
    let (status, found) = server.post(history("partner"), Some(&staff)).await;
    assert_eq!(status, 200, "{found}");
    assert_eq!(found["rows"][0]["action"], "partners.create", "{found}");
    // A kind no module writes has no history to read.
    let (status, body) = server.post(history("no_such_kind"), Some(&staff)).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["code"], "audit.no_such_kind");

    // A customer following a link reads no history of the laboratory's.
    let (status, issued) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "customer_portal.issue",
                                "context": { "partner": partner["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{issued}");
    let (status, opened) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "customer_portal.open",
                                "context": { "link": issued["secretLink"] } }),
            None,
        )
        .await;
    assert_eq!(status, 200, "{opened}");
    let customer = opened["token"].as_str().expect("a portal session");
    let (status, body) = server.post(history("partner"), Some(customer)).await;
    assert_eq!(status, 403, "{body}");
    let (status, body) = server
        .post(server.action("audit.list"), Some(customer))
        .await;
    assert_eq!(status, 403, "{body}");

    // Nor does anybody in a workspace without the module the record
    // belongs to, the owner included. No row means denied.
    xlarge_platform::entitlement::revoke(&server.db, "acme", "partners")
        .await
        .expect("revoked");
    let owner = server.owner().await;
    let (status, body) = server.post(history("partner"), Some(&owner)).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "audit.not_yours_to_read");
}

#[tokio::test]
async fn a_new_invoice_prints_the_company_partners_card_name() -> xlarge_platform::error::Result<()>
{
    use serde_json::json;
    use xlarge_platform::{context::Ctx, identity};

    let server = ready().await;
    let owner = server.owner().await;
    server.sells().await;
    let ctx = Ctx::open(&server.db, &server.files, server.tenant.as_str(), &owner).await?;
    let registry = crate::modules::registry()?;
    let call = |action: &'static str, input| registry.call(&ctx, action, input);
    let id = identity::company_of(ctx.handle(), "the")
        .await?
        .partner
        .expect("the company's partner");
    let before = call("partners.get", json!({"id":id})).await?;
    call("partners.update",json!({"id":id, "version":before["version"],"taxNumber":"0010000009","city":"Ankara","address":"Gul Sokak 3"})).await?;
    let card = call("partners.get", json!({"id":id})).await?;
    let draft = call("invoice.create", json!({"partner":id})).await?;
    let invoice = &draft["id"];
    call("invoice.add_line", json!({"id":invoice,"description":"Analysis","qty":"1","unitPrice":"100","vatCode":"KDV20"})).await?;
    let now = call("invoice.invoice", json!({"id":invoice})).await?;
    call(
        "invoice.issue",
        json!({"id":invoice,"version":now["version"]}),
    )
    .await?;
    let paper = call("invoice.ubl", json!({"id":invoice})).await?;
    let xml = paper["printed"]["xml"].as_str().expect("the printed file");
    let buyer = xml
        .split_once("<cac:AccountingCustomerParty>")
        .expect("the customer")
        .1;
    assert!(buyer.contains(card["name"].as_str().unwrap()), "{buyer}");
    call(
        "partners.update",
        json!({"id":id,"version":card["version"],"name":"Corrected by hand"}),
    )
    .await?;
    let again = call("invoice.ubl", json!({"id":invoice})).await?;
    assert_eq!(again["printed"], paper["printed"]);
    Ok(())
}
