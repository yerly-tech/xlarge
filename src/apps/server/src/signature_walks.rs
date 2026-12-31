//! A signature as whoever checks it meets it: the public page, the list taken
//! away as a file, the owner's takeout put back somewhere else, and the
//! operator's new server key. The document is a page of this test's own, signed
//! through what `esign` publishes, as a core build wires no report source.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_module_esign::model::{Grant, Signature};
use xlarge_module_esign::{matrix, published, signing};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::second_step::Key;

use crate::admin::{TenantCommand, restore, tenant_command};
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
    assert!(body.contains("<dd class=\"fine\">Ed25519</dd>"), "{body}");

    let token = fixture.owner().await;
    let csv = fixture
        .bytes("/api/v1/export/esign.list?shape=csv&language=en", &token)
        .await;
    let csv = String::from_utf8(csv).expect("text");
    for said in ["How it is signed", "Two ways", "One way", NAMES, "Ed25519"] {
        assert!(csv.contains(said), "{said}: {csv}");
    }
    let pdf = fixture
        .bytes("/api/v1/export/esign.list?shape=pdf&language=tr", &token)
        .await;
    assert!(pdf.starts_with(b"%PDF"));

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
    for id in [new.id.as_str(), OLD] {
        published::check(&there, id, PAGE).await.expect(id);
    }
    assert_eq!(sign(&there, b"pH 7.2").await.key, new.key);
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
