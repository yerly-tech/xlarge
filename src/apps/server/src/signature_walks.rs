//! A signature as whoever checks it meets it: the public page, the list taken
//! away as a file, the owner's takeout put back somewhere else, and the
//! operator's new server key, right after an upgrade and in a closed workspace
//! too. The document is a page of this test's own, signed through what `esign`
//! publishes, as a core build wires no report source.
#![cfg(test)]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xlarge_module_esign::model::{Grant, Signature};
use xlarge_module_esign::{matrix, published, signing};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::second_step::Key;
use xlarge_platform::tenant::{self, State};

use crate::admin::{TenantCommand, restore, tenant_command, tenant_handle};
use crate::walk_helpers::{Fixture, ready};

const NAMES: &str = "ECDSA P-384 (SHA-384) + ML-DSA-65";
const OLD: &str = "01OLDSIGNATURE";
const PAGE: &[u8] = b"pH 7.1";
/// The key of a workspace from before and its signature of `PAGE`, as that
/// version wrote them. The private half was thirty-two sevens.
const OLD_PUBLIC: &str = "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=";
const OLD_SIGNATURE: &str =
    "oFrZjTyAxb9qMBIesbx0fChie7vUC33Cq+j4EyUzA/uxmpxOqVtWuIDGd0amuRFP5iRPqfyD7eU27Zg9HhX2Dw==";
const OLD_PRIVATE: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

fn sealing() -> &'static Key {
    xlarge_platform::agents::settings()
        .sealing
        .as_deref()
        .expect("a server key")
}

async fn owner(fixture: &Fixture) -> Ctx {
    let token = fixture.owner().await;
    Ctx::open(&fixture.db, &fixture.files, fixture.tenant.as_str(), &token)
        .await
        .expect("the owner's session")
}

async fn sign(who: &Ctx, bytes: &[u8]) -> Signature {
    let input = serde_json::from_value(json!({
        "documentKind": "report", "documentId": "a-page", "meaning": "reviewed",
        "password": "a long enough password",
    }))
    .expect("an input");
    published::sign_bytes(who, input, bytes)
        .await
        .expect("signed")
}

/// A write past the table's rules, as a restore or a stolen database makes it.
async fn past_the_rules(handle: &Handle, sql: &str) {
    handle
        .conn()
        .query(format!("OPTION IMPORT; {sql}"))
        .await
        .expect("a query")
        .check()
        .expect("written");
}

/// The key and the signature a workspace had before the upgrade.
async fn with_an_old_signature(who: &Ctx) {
    let grant: Grant = serde_json::from_value(json!({
        "documentKind": "report", "meaning": "reviewed", "role": "owner",
    }))
    .expect("a grant");
    matrix::grant(who, grant).await.expect("a right");
    past_the_rules(
        who.handle(),
        &format!(
            "CREATE signing_key:the SET public_key = '{OLD_PUBLIC}', private_sealed = '{}', key_id = '{}',
                 algorithm = 'ed25519', created_at = d'2026-11-01T08:00:00Z';
             CREATE type::record('signature', '{OLD}') SET company = company:the,
                 document_kind = 'report', document_id = 'an-old-page', digest = '{digest}',
                 sig = '{OLD_SIGNATURE}', signer = type::record('app_user', '{}'), signer_name = 'Owner',
                 meaning = 'reviewed', at = d'2026-11-03T08:15:30Z', chain = '{digest}',
                 kind = 'ordinary'",
            sealing().seal(&[7; 32]).expect("sealed"),
            sealing().id(),
            who.actor(),
            digest = signing::digest(PAGE),
        ),
    )
    .await;
}

async fn sealed(handle: &Handle) -> Vec<Value> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE private_sealed FROM signing_key")
        .await
        .expect("a query");
    found.take(0).expect("sealed keys")
}

/// A stranger is told in plain words how many ways a document is signed, with
/// the algorithms in small print; a forged one is refused on the same page. The
/// owner's file of the list says both.
#[tokio::test]
async fn the_page_and_the_file_say_how_a_document_is_signed() {
    let fixture = ready().await;
    let who = owner(&fixture).await;
    with_an_old_signature(&who).await;
    let new = sign(&who, PAGE).await;
    let page = |id: String| {
        let fixture = &fixture;
        async move {
            let (status, _, body) = fixture.opened(&format!("/verify/signature/{id}")).await;
            (status, String::from_utf8(body).expect("a page"))
        }
    };
    let (status, body) = page(new.id.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("This document is signed two ways."), "{body}");
    assert!(
        body.contains(&format!("<dd class=\"fine\">{NAMES}</dd>")),
        "{body}"
    );
    assert!(body.contains(&new.key), "{body}");
    assert!(!body.contains(who.actor()), "no account id: {body}");
    let (status, body) = page(OLD.into()).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("signed one way"), "{body}");
    assert!(
        body.contains("checked only with the original document"),
        "{body}"
    );
    assert!(body.contains("<dd class=\"fine\">Ed25519</dd>"), "{body}");
    let request = |id: &str| {
        axum::http::Request::builder()
            .uri(format!("/verify/signature/{id}"))
            .header("accept", "application/json")
            .header("accept-language", "de")
            .body(axum::body::Body::empty())
            .expect("a request")
    };
    let (status, old) = fixture.send_json(request(OLD)).await;
    assert_eq!(status, 200);
    assert_eq!(
        old["notice"],
        crate::modules::dictionary("de").expect("the dictionary")["esign.page.one"]
    );
    assert!(old.get("holds").is_none() && old.get("statement").is_none());
    let (status, empty) = fixture.send_json(request("")).await;
    assert_eq!((status, empty), (404, json!({"found":false})));

    let token = fixture.owner().await;
    let csv = fixture
        .bytes("/api/v1/export/esign.list?shape=csv&language=en", &token)
        .await;
    let csv = String::from_utf8(csv).expect("text");
    for said in [
        "How it is signed",
        "Two ways",
        "One way",
        "only with the original document",
        NAMES,
        "Ed25519",
    ] {
        assert!(csv.contains(said), "{said}: {csv}");
    }
    let pdf = fixture
        .bytes("/api/v1/export/esign.list?shape=pdf&language=tr", &token)
        .await;
    assert!(pdf.starts_with(b"%PDF"));
    // The letters and digits alone: a narrow column breaks its words anywhere.
    let plain = |text: &str| {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    let words = xlarge_platform::extract::words("list.pdf", "application/pdf", &pdf);
    let words = plain(&words.expect("the words of the page"));
    // turkish-on-purpose: the cells of the two columns, as the page prints them.
    for said in ["İki yöntemle", "Tek yöntemle", NAMES, "Ed25519"] {
        assert!(words.contains(&plain(said)), "{said}: {words}");
    }

    past_the_rules(
        who.handle(),
        &format!(
            "UPDATE type::record('signature', '{}') SET meaning = 'approved'",
            new.id
        ),
    )
    .await;
    let (status, body) = page(new.id.clone()).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("could not be confirmed"), "{body}");
    assert!(!body.contains("signed two ways"), "{body}");
}

/// A takeout carries every key, sealed, and what it is restored into checks the
/// old signature and the new one, and signs on with the same key.
#[tokio::test]
async fn a_restored_workspace_checks_every_signature_and_signs_on() {
    let fixture = ready().await;
    let who = owner(&fixture).await;
    with_an_old_signature(&who).await;
    let new = sign(&who, PAGE).await;
    let takeout = xlarge_platform::tenant::export(&fixture.db, &fixture.files, "acme")
        .await
        .expect("a takeout");
    let keys = sealed(who.handle()).await;
    assert_eq!(keys.len(), 2);
    for key in keys {
        let key = key.as_str().expect("sealed").to_owned();
        assert!(takeout.contains(&key), "a key stayed behind");
        let private = sealing().open(&key).expect("opened");
        // The private line holds each half in base64; the old one is a seed.
        let line = String::from_utf8_lossy(&private).into_owned();
        for half in line.split(' ').filter_map(|half| half.split_once(':')) {
            assert!(
                !takeout.contains(half.1),
                "a private half left in the clear"
            );
        }
    }
    assert!(
        !takeout.contains(OLD_PRIVATE),
        "a private half left in the clear"
    );

    let (copy, _) = restore(
        &fixture.db,
        &fixture.files,
        "acme_restored",
        "Acme",
        &takeout,
        "acme.xlarge",
    )
    .await
    .expect("restored");
    let password = "a long enough password";
    let id = copy.id().expect("an id");
    let handle = fixture.db.tenant(&id).await.expect("a handle");
    let grant = xlarge_platform::identity::sign_in(&handle, "owner@example.com", password)
        .await
        .expect("signed in");
    let there = Ctx::open(&fixture.db, &fixture.files, &copy.key, &grant.token)
        .await
        .expect("a session");
    assert_ne!(there.tenant().as_str(), who.tenant().as_str());
    assert!(
        xlarge_platform::audit::verify(&handle)
            .await
            .expect("the chain")
            .is_whole()
    );
    assert_eq!(
        signing::verify(&there, &new.id)
            .await
            .expect("restored signature")
            .key,
        new.key
    );
    for id in [new.id.as_str(), OLD] {
        published::check(&there, id, PAGE).await.expect(id);
    }
    assert_eq!(sign(&there, b"pH 7.2").await.key, new.key);
    // Verification still works on a server that cannot open the old seals.
    signing::seal_again(&handle, sealing(), &Key::generate())
        .await
        .expect("resealed");
    for id in [new.id.as_str(), OLD] {
        signing::verify(&there, id).await.expect(id);
        published::check(&there, id, PAGE).await.expect(id);
    }
}

#[tokio::test]
async fn losing_the_key_installation_reply_keeps_the_creation_entry() {
    let fixture = ready().await;
    let who = owner(&fixture).await;
    with_an_old_signature(&who).await;
    let input = serde_json::from_value(json!({
        "documentKind": "report", "documentId": "a-page", "meaning": "reviewed",
        "password": "a long enough password",
    }))
    .expect("a sign input");
    let lost = xlarge_platform::db::reply_lost(
        |body| body.contains("CREATE type::record('signing_key',"),
        published::sign_bytes(&who, input, PAGE),
    )
    .await
    .expect_err("a lost reply");
    assert_eq!(lost.code, "db.outcome_unknown");
    let key = signing::public_key(&who).await.expect("a key");
    let entry = xlarge_platform::audit::head(who.handle())
        .await
        .expect("the chain")
        .expect("a creation entry");
    assert_eq!(entry.action, "esign.generate_key");
    assert_eq!(entry.subject_id.as_deref(), Some(key.id.as_str()));
    let signed = sign(&who, PAGE).await;
    assert_eq!(signed.key, key.id);
    published::check(&who, &signed.id, PAGE)
        .await
        .expect("retried signature");
}

/// The operator's command seals every key again under a new server key, says so
/// in the chain, and changes no signature.
#[tokio::test]
async fn the_operator_seals_the_signing_keys_again() {
    let fixture = ready().await;
    let who = owner(&fixture).await;
    with_an_old_signature(&who).await;
    let new = sign(&who, PAGE).await;
    let folder = std::env::temp_dir().join(format!("xlarge-reseal-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let file = |name: &str, byte: &str| {
        let path = folder.join(name);
        std::fs::write(&path, byte.repeat(32)).expect("written");
        path
    };
    let (from, to) = (file("old", "a1"), file("new", "b2"));
    let old = Key::from_file(&from).expect("a key");
    signing::seal_again(who.handle(), sealing(), &old)
        .await
        .expect("under a key that has a file");
    tenant_command(
        &fixture.db,
        &fixture.files,
        TenantCommand::ResealSigningKeys {
            tenant: "acme".into(),
            from,
            to: to.clone(),
        },
    )
    .await
    .expect("sealed again");
    let next = Key::from_file(&to).expect("a key");
    let keys = sealed(who.handle()).await;
    assert_eq!(keys.len(), 2);
    for key in keys {
        next.open(key.as_str().expect("sealed")).expect("opened");
    }
    for id in [new.id.as_str(), OLD] {
        published::check(&who, id, PAGE).await.expect(id);
    }
    let head = xlarge_platform::audit::head(who.handle())
        .await
        .expect("the chain")
        .expect("an entry");
    assert_eq!(head.action, "esign.seal_again");
    let _ = std::fs::remove_dir_all(&folder);
}

/// The esign tables as the version before this one had them.
const BEFORE: &str = include_str!("../../../modules/esign/tests/fixtures/schema-v5.surql");

/// The old server key and the new one, as the files an operator has. The
/// workspace's keys are sealed with the old one.
async fn key_files(who: &Ctx, test: &str) -> (PathBuf, PathBuf) {
    let folder = std::env::temp_dir().join(format!("xlarge-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let (from, to) = (folder.join("old"), folder.join("new"));
    std::fs::write(&from, "a1".repeat(32)).expect("written");
    std::fs::write(&to, "b2".repeat(32)).expect("written");
    signing::seal_again(who.handle(), sealing(), &key(&from))
        .await
        .expect("under a key that has a file");
    (from, to)
}

fn key(file: &Path) -> Key {
    Key::from_file(file).expect("a key")
}

async fn reseal(fixture: &Fixture, from: &Path, to: &Path) -> Result<()> {
    let command = TenantCommand::ResealSigningKeys {
        tenant: "acme".into(),
        from: from.into(),
        to: to.into(),
    };
    tenant_command(&fixture.db, &fixture.files, command).await
}

/// How many of the workspace's keys this one opens.
async fn opened_by(handle: &Handle, key: &Key) -> usize {
    let keys = sealed(handle).await;
    keys.iter()
        .filter(|sealed| key.open(sealed.as_str().expect("sealed")).is_ok())
        .count()
}

/// The newest entry's number, what it says was done, and its counts.
async fn last_entry(handle: &Handle) -> (i64, String, [Value; 3]) {
    let entry = xlarge_platform::audit::head(handle)
        .await
        .expect("the chain")
        .expect("an entry");
    let input = entry.input.unwrap_or_default();
    let counts = ["keys", "moved", "left"].map(|name| input[name].clone());
    (entry.seq, entry.action, counts)
}

/// Stopped on the version before, upgraded, and the command run before the new
/// server has started once: the workspace is brought up to this build first.
#[tokio::test]
async fn the_signing_keys_are_sealed_again_right_after_an_upgrade() {
    let fixture = ready().await;
    let who = owner(&fixture).await;
    with_an_old_signature(&who).await;
    let (from, to) = key_files(&who, "reseal-upgrade").await;
    let server = fixture
        .db
        .tenant_as_server(&fixture.tenant)
        .await
        .expect("a handle");
    server
        .conn()
        .query("REMOVE TABLE signing_key_in_use; DELETE _schema_version WHERE module = 'esign';")
        .await
        .expect("a query")
        .check()
        .expect("removed");
    xlarge_platform::schema::apply(&server, "esign", 5, BEFORE)
        .await
        .expect("the schema before");

    reseal(&fixture, &from, &to).await.expect("sealed again");
    assert_eq!(opened_by(who.handle(), &key(&to)).await, 1);
    published::check(&who, OLD, PAGE).await.expect("it holds");
    // The next signature is made the new way, so the schema is this build's.
    let new = sign(&who, PAGE).await;
    published::check(&who, &new.id, PAGE)
        .await
        .expect("it holds");
    let _ = std::fs::remove_dir_all(from.parent().expect("a folder"));
}

/// A workspace that is kept and not served has its keys sealed again, and
/// stays closed. A deleted one is refused, and its database is not made again.
#[tokio::test]
async fn a_closed_workspace_is_sealed_again_and_stays_closed() {
    let fixture = ready().await;
    let who = owner(&fixture).await;
    with_an_old_signature(&who).await;
    sign(&who, PAGE).await;
    let (from, to) = key_files(&who, "reseal-closed").await;
    for (state, from, to) in [
        (State::Suspended, &from, &to),
        (State::Exported, &to, &from),
    ] {
        tenant::set_state(&fixture.db, "acme", state)
            .await
            .expect("closed");
        reseal(&fixture, from, to).await.expect("sealed again");
        assert_eq!(opened_by(who.handle(), &key(to)).await, 2);
        let record = tenant::get(&fixture.db, "acme").await.expect("a record");
        assert_eq!(record.state().expect("a state"), state);
        let shut = tenant_handle(&fixture.db, "acme").await.map(|_| ());
        assert_eq!(shut.expect_err("closed").code, "tenant.not_served");
    }

    tenant::delete(&fixture.db, &fixture.files, "acme")
        .await
        .expect("deleted");
    let gone = reseal(&fixture, &from, &to).await.expect_err("gone");
    assert_eq!(gone.code, "tenant.deleted");
    assert_eq!(crate::main_walks::tables_in(&fixture.db, "acme").await, 0);
    let _ = std::fs::remove_dir_all(from.parent().expect("a folder"));
}

/// No key and a wrong old key end in an error with words, and leave no entry.
/// A run that stopped half way is finished by the next, whose entry counts
/// every key; one more run says that it was done already.
#[tokio::test]
async fn sealing_again_says_done_only_when_it_is() {
    let fixture = ready().await;
    let who = owner(&fixture).await;
    let folder = std::env::temp_dir().join(format!("xlarge-reseal-none-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let unrelated = folder.join("unrelated");
    std::fs::write(&unrelated, "c3".repeat(32)).expect("written");
    let nothing = reseal(&fixture, &unrelated, &unrelated).await;
    assert_eq!(nothing.expect_err("no key").code, "esign.no_key");

    with_an_old_signature(&who).await;
    sign(&who, PAGE).await;
    let (from, to) = key_files(&who, "reseal-twice").await;
    let (keys, before) = (sealed(who.handle()).await, last_entry(who.handle()).await);
    let wrong = reseal(&fixture, &unrelated, &to).await.expect_err("wrong");
    assert_eq!(wrong.code, "esign.seal_wrong_key");
    let said = crate::boot::hint(&wrong).expect("words");
    assert!(said.contains("does not open"), "{said}");
    assert_eq!(sealed(who.handle()).await, keys);
    assert_eq!(last_entry(who.handle()).await, before);

    // Stopped after the first of the two.
    past_the_rules(
        who.handle(),
        &format!(
            "UPDATE signing_key:the SET private_sealed = '{}', key_id = '{}'",
            key(&to).seal(&[7; 32]).expect("sealed"),
            key(&to).id()
        ),
    )
    .await;
    for moved in [1, 0] {
        reseal(&fixture, &from, &to).await.expect("sealed again");
        assert_eq!(opened_by(who.handle(), &key(&to)).await, 2);
        let (_, action, counts) = last_entry(who.handle()).await;
        assert_eq!(action, "esign.seal_again");
        assert_eq!(counts, [json!(2), json!(moved), json!(0)]);
    }
    let _ = std::fs::remove_dir_all(from.parent().expect("a folder"));
    let _ = std::fs::remove_dir_all(&folder);
}
