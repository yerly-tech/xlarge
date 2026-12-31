//! A signature made two ways: each half alone is worth nothing, nothing in a
//! signature can be renamed, and one from before stays as it was.

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use xlarge_module_esign::model::Signature;
use xlarge_module_esign::signing::SealedAgain;
use xlarge_module_esign::{matrix, signing};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::second_step::Key;
use xlarge_platform::{agents, audit, schema};

use crate::rules::{REPORT, as_reviewed, empty, grant_role, person, totp_key};

const PASSWORD: &str = "a long enough password";
pub(crate) const TWO_WAYS: &str = "ecdsa-p384-sha384+ml-dsa-65";
/// The tables as the version before this one had them.
const BEFORE: &str = include_str!("fixtures/schema-v5.surql");
pub(crate) const OLD_SEED: [u8; 32] = [7; 32];
pub(crate) const OLD: &str = "01OLDSIGNATURE";

pub(crate) async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    let mut response = handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let last = response.num_statements() - 1;
    response.take(last).map_err(AppError::from)
}

/// A write past every rule of the table, as somebody with the database's own
/// password makes it: an import runs no event.
pub(crate) async fn past_the_rules(handle: &Handle, sql: &str) -> Result<()> {
    rows(handle, &format!("OPTION IMPORT; {sql}"))
        .await
        .map(|_| ())
}

pub(crate) fn server_key() -> &'static Key {
    agents::settings().sealing.as_deref().expect("a server key")
}

pub(crate) async fn sign(who: &Ctx, bytes: &[u8]) -> Result<Signature> {
    signing::sign_bytes(who, as_reviewed("a-page", Some(PASSWORD), None), bytes).await
}

/// A workspace with a manager who may sign, and its own key.
pub(crate) async fn ready() -> Result<(Db, Handle, Ctx)> {
    let (db, handle) = empty().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let who = person(&db, &handle, "analyst@example.com").await?;
    matrix::grant(&who, grant_role("report", "reviewed", "manager")).await?;
    signing::generate(&who).await?;
    Ok((db, handle, who))
}

/// A workspace of the version before, with its one Ed25519 key and a report
/// signed with it, as that version wrote them.
pub(crate) async fn from_before() -> Result<(Db, Handle, Ctx)> {
    let (db, handle) = empty().await?;
    schema::apply(&handle, "esign", 5, BEFORE).await?;
    let who = person(&db, &handle, "analyst@example.com").await?;
    matrix::grant(&who, grant_role("report", "reviewed", "manager")).await?;
    let pair = Ed25519KeyPair::from_seed_unchecked(&OLD_SEED).expect("a seed");
    let bytes = signing::document(&handle, "report", REPORT).await?;
    handle
        .guarded(
            "CREATE type::record('signing_key', 'the') SET public_key = $public,
                 private_sealed = $sealed, key_id = $server, algorithm = 'ed25519';
             CREATE type::record('signature', $id) SET document_kind = 'report',
                 document_id = $document, company_name = 'Water Works', digest = $digest,
                 sig = $sig, signer = type::record('app_user', $signer),
                 signer_name = 'Somebody', meaning = 'reviewed',
                 at = d'2026-11-03T08:15:30.123456789Z', chain = $digest, kind = 'ordinary';",
        )
        .bind("public", STANDARD.encode(pair.public_key().as_ref()))
        .bind("sealed", server_key().seal(&OLD_SEED)?)
        .bind("server", server_key().id())
        .bind("id", OLD)
        .bind("document", REPORT)
        .bind("digest", signing::digest(&bytes))
        .bind("sig", STANDARD.encode(pair.sign(&bytes).as_ref()))
        .bind("signer", who.actor())
        .run()
        .await?;
    Ok((db, handle, who))
}

/// Each half forged alone, one half taken away, the two in each other's place,
/// and every name in the signature changed: the page and the check with the
/// document both refuse it. Put back as it was, it holds.
#[tokio::test]
async fn neither_half_alone_and_no_other_name_is_a_signature() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, b"pH 7.1").await?;
    assert_eq!(
        (good.ways.as_str(), good.algorithm.as_str()),
        ("two", TWO_WAYS)
    );
    let other = sign(&who, b"pH 7.2").await?;
    let halves = |row: &Signature| -> [String; 2] {
        let (a, b) = row.signature.split_once(' ').expect("two halves");
        [a.into(), b.into()]
    };
    let ([a, b], [other_a, other_b]) = (halves(&good), halves(&other));
    // A second key of the same kind, not in use.
    let foreign = xlarge_module_esign::signing::digest(b"another public half");
    past_the_rules(
        &handle,
        &format!(
            "CREATE type::record('signing_key', '{foreign}') SET algorithm = '{TWO_WAYS}',
                 public_key = '{}', private_sealed = 'x', key_id = '0123456789abcdef'",
            signing::public_key(&who).await?.public_key
        ),
    )
    .await?;
    let id = &good.id;
    let row = format!("type::record('signature', '{id}')");
    let kept = rows(&handle, &format!("SELECT * FROM {row}")).await?;
    let forged = [
        format!("sig = '{other_a} {b}'"),
        format!("sig = '{a} {other_b}'"),
        format!("sig = '{other_a} {other_b}'"),
        format!("sig = '{a}'"),
        format!("sig = '{b}'"),
        format!("sig = '{b} {a}'"),
        // Down to what a signature from before looks like, whole or in part.
        "signing_key = NONE, algorithm = NONE, digest_algorithm = NONE".into(),
        format!(
            "signing_key = NONE, algorithm = NONE, digest_algorithm = NONE, sig = '{}'",
            a.split_once(':').expect("a name").1
        ),
        "algorithm = NONE".into(),
        "signing_key = NONE".into(),
        format!("signing_key = type::record('signing_key', '{foreign}')"),
        "signing_key = signing_key:gone".into(),
        // And what it says of the document.
        format!("digest = '{}'", other.digest),
        "meaning = 'approved'".into(),
        "document_id = 'another-page'".into(),
        "signer_name = 'Somebody Else'".into(),
        "company_name = 'Water Works'".into(),
        "at = at + 1ns".into(),
    ];
    for change in forged {
        past_the_rules(&handle, &format!("UPDATE {row} SET {change}")).await?;
        for (by, asked) in [
            ("the page", signing::verify(&who, id).await),
            ("the check", signing::check(&who, id, b"pH 7.1").await),
        ] {
            // A workspace that never had an old key has none to check with.
            let code = asked.expect_err(&format!("{by}: {change}")).code;
            assert!(
                ["esign.does_not_hold", "esign.no_key"].contains(&code.as_str()),
                "{by}: {change}: {code}"
            );
        }
        past_the_rules(
            &handle,
            &format!(
                "UPDATE {row} SET sig = '{}', signing_key = type::record('signing_key', '{}'),
                     algorithm = '{TWO_WAYS}', digest_algorithm = 'sha256', digest = '{}',
                     meaning = 'reviewed', document_id = 'a-page', signer_name = 'Somebody',
                     company_name = NONE, at = <datetime>'{}'",
                good.signature,
                good.key,
                good.digest,
                good.at.to_rfc3339()
            ),
        )
        .await?;
        signing::check(&who, id, b"pH 7.1").await?;
    }
    assert_eq!(rows(&handle, &format!("SELECT * FROM {row}")).await?, kept);
    // Its own bytes, and no others.
    signing::check(&who, &other.id, b"pH 7.2").await?;
    let wrong = signing::check(&who, &other.id, b"pH 7.1").await;
    assert_eq!(wrong.expect_err("another page").code, "esign.does_not_hold");
    Ok(())
}

/// Relabelled as one from before in a workspace that has the old key, a new
/// signature is still refused, and so is an old one relabelled as new.
#[tokio::test]
async fn a_signature_cannot_be_moved_between_old_and_new() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let new = sign(&who, b"pH 7.1").await?;
    let half = new.signature.split(' ').next().expect("a half");
    let half = half.split_once(':').expect("a name").1;
    for (id, change) in [
        (
            new.id.as_str(),
            "signing_key = NONE, algorithm = NONE, digest_algorithm = NONE".to_string(),
        ),
        (new.id.as_str(), format!("sig = '{half}'")),
        (
            OLD,
            format!(
                "signing_key = type::record('signing_key', '{}'), algorithm = '{TWO_WAYS}',
                     digest_algorithm = 'sha256'",
                new.key
            ),
        ),
    ] {
        past_the_rules(
            &handle,
            &format!("UPDATE type::record('signature', '{id}') SET {change}"),
        )
        .await?;
        let refused = signing::verify(&who, id).await.expect_err(&change);
        assert_eq!(refused.code, "esign.does_not_hold", "{change}");
    }
    Ok(())
}

/// Only the original Ed25519 key and the original storage format identify
/// an earlier signature. The two views must agree with the public lookup.
#[tokio::test]
async fn the_list_and_detail_recognize_only_the_original_old_key() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let bytes = signing::document(&handle, "report", REPORT).await?;
    for (change, expected) in [
        ("RETURN []", "one"),
        ("CREATE signing_key:copy CONTENT object::remove((SELECT * FROM ONLY signing_key:the), 'id');
          UPDATE signature SET signing_key = signing_key:copy", "invalid"),
        ("UPDATE signature SET signing_key = NONE, algorithm = 'ed25519'", "invalid"),
        ("UPDATE signature SET algorithm = NONE;
          UPDATE signing_key:the SET algorithm = 'ml-dsa-65'", "invalid"),
        ("UPDATE signing_key:the SET algorithm = 'ed25519', public_key = 'bad'", "invalid"),
        ("DELETE signing_key:the", "invalid"),
    ] {
        past_the_rules(&handle, change).await?;
        let filter = serde_json::from_value(json!({})).expect("an empty filter");
        assert_eq!(signing::list(&who, filter).await?.rows[0].ways, expected, "{change}");
        assert_eq!(signing::get(&who, OLD).await?.ways, expected, "{change}");
        for answer in [signing::verify(&who, OLD).await, signing::check(&who, OLD, &bytes).await] {
            if expected == "one" {
                assert_eq!(answer?.ways, expected);
            } else {
                assert_eq!(answer.expect_err(change).code, "esign.does_not_hold");
            }
        }
    }
    Ok(())
}

/// The upgrade changes no byte of an old signature or its key, twice too. It is
/// read as Ed25519 and checks as it did. The next signature gives the workspace
/// its new key, and the old one signs nothing more.
#[tokio::test]
async fn a_signature_from_before_stays_and_the_next_one_is_made_two_ways() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    let all = "SELECT * FROM signature ORDER BY id";
    let keys = "SELECT * FROM signing_key ORDER BY id";
    let (signatures, key) = (rows(&handle, all).await?, rows(&handle, keys).await?);
    xlarge_module_esign::migrate(&handle).await?;
    rows(
        &handle,
        "UPDATE _schema_version:esign SET version = 5, fingerprint = NONE",
    )
    .await?;
    xlarge_module_esign::migrate(&handle).await?;
    assert_eq!(rows(&handle, all).await?, signatures);
    assert_eq!(rows(&handle, keys).await?, key);

    let bytes = signing::document(&handle, "report", REPORT).await?;
    let old = signing::check(&who, OLD, &bytes).await?;
    // Ed25519 is the same every time: this is the signature of 2026.
    assert_eq!(
        old.signature,
        signatures[0]["sig"].as_str().expect("a signature")
    );
    assert_eq!(old.public_key, key[0]["public_key"]);
    assert_eq!(
        (old.ways.as_str(), old.algorithm.as_str()),
        ("one", "ed25519")
    );
    assert_eq!(
        (old.key.as_str(), old.digest_algorithm.as_str()),
        ("the", "sha256")
    );
    assert!(old.statement.is_none());
    assert!(old.notice.is_none());
    let lookup = signing::verify(&who, OLD).await?;
    assert!(
        lookup
            .notice
            .as_deref()
            .expect("an earlier signature")
            .contains("checked only with the original document")
    );
    let changed = signing::check(&who, OLD, b"another report").await;
    assert_eq!(changed.expect_err("changed").code, "esign.does_not_hold");
    assert_eq!(signing::public_key(&who).await?.id, "the");

    // Nobody pressed anything: signing is all it takes.
    let new = signing::sign(&who, as_reviewed(REPORT, Some(PASSWORD), None)).await?;
    assert_eq!(
        (new.ways.as_str(), new.algorithm.as_str()),
        ("two", TWO_WAYS)
    );
    let made = signing::public_key(&who).await?;
    assert_eq!(made.id, new.key);
    assert_eq!(
        signing::generate(&who).await.expect_err("made").code,
        "esign.key_exists"
    );
    signing::check(&who, &new.id, &bytes).await?;
    signing::check(&who, OLD, &bytes).await?;
    let written = rows(
        &handle,
        "SELECT VALUE action FROM audit WHERE action IN ['esign.generate_key', 'esign.sign']
             ORDER BY seq",
    )
    .await?;
    assert_eq!(written, [json!("esign.generate_key"), json!("esign.sign")]);
    assert!(audit::verify(&handle).await?.is_whole());

    // The database holds it too: no old-style signature, no old-style key.
    for refused in [
        "CREATE signature CONTENT object::remove((SELECT * FROM ONLY signature:01OLDSIGNATURE), 'id')",
        "CREATE signing_key CONTENT object::remove((SELECT * FROM ONLY signing_key:the), 'id')",
        "UPDATE signing_key_in_use:the SET key = signing_key:the",
    ] {
        let err = rows(&handle, refused).await.expect_err(refused);
        assert!(err.code.starts_with("esign."), "{refused}: {}", err.code);
    }
    Ok(())
}

/// Two keys asked for at once leave one, whether an administrator presses the
/// button twice or two people sign at the same moment after the upgrade.
#[tokio::test]
async fn two_keys_made_at_once_leave_one() -> Result<()> {
    let (db, handle) = empty().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let who = person(&db, &handle, "analyst@example.com").await?;
    let (a, b) = tokio::join!(signing::generate(&who), signing::generate(&who));
    let (won, lost) = if a.is_ok() { (a, b) } else { (b, a) };
    assert_eq!(lost.expect_err("one of the two").code, "esign.key_exists");
    let count = "SELECT VALUE record::id(id) FROM signing_key WHERE algorithm != 'ed25519'";
    let kept = rows(&handle, count).await?;
    assert_eq!(kept, [json!(won?.id)]);

    let (db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let second = person(&db, &handle, "second@example.com").await?;
    let (a, b) = tokio::join!(sign(&who, b"one"), sign(&second, b"two"));
    let (a, b) = (a?, b?);
    assert_eq!(a.key, b.key);
    assert_eq!(rows(&handle, count).await?, [json!(a.key)]);
    signing::check(&who, &a.id, b"one").await?;
    signing::check(&who, &b.id, b"two").await?;
    Ok(())
}

/// The private half is sealed again under a new server key and nothing else of
/// the key changes. Where the server has no key that opens it, signing says so
/// before the password, a new key can be made, and the old signatures hold.
#[tokio::test]
async fn a_key_is_sealed_again_and_one_that_cannot_be_opened_is_replaced() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let first = sign(&who, b"one").await?;
    let public = "SELECT id, public_key, algorithm, created_at FROM signing_key ORDER BY id";
    let was = rows(&handle, public).await?;
    // The second step's key is this server's as well, so it still signs.
    for moved in [1, 0] {
        assert_eq!(
            signing::seal_again(&handle, server_key(), totp_key()).await?,
            SealedAgain {
                under_new: 1,
                moved,
                left: 0
            }
        );
    }
    assert_eq!(sign(&who, b"two").await?.key, first.key);
    assert_eq!(rows(&handle, public).await?, was);
    let sealed = rows(&handle, "SELECT VALUE private_sealed FROM signing_key").await?;
    totp_key().open(sealed[0].as_str().expect("sealed"))?;

    let lost = Key::generate();
    signing::seal_again(&handle, totp_key(), &lost).await?;
    let wrong = as_reviewed("a-page", Some("not the password"), None);
    let refused = signing::sign_bytes(&who, wrong, b"three").await;
    assert_eq!(refused.expect_err("not here").code, "esign.key_elsewhere");
    let made = signing::generate(&who).await?;
    assert_ne!(made.id, first.key);
    assert_eq!(sign(&who, b"three").await?.key, made.id);
    let checked = signing::check(&who, &first.id, b"one").await?;
    assert_eq!(checked.key, first.key, "its own key, not the newest");
    assert_eq!(rows(&handle, public).await?.len(), 2);
    Ok(())
}

/// Damage the seal of every key there is, and leave the id beside it.
pub(crate) async fn damage_the_seals(handle: &Handle) -> Result<()> {
    rows(
        handle,
        "UPDATE signing_key SET private_sealed = string::reverse(private_sealed)",
    )
    .await
    .map(|_| ())
}

/// A seal that names this server's key and does not open is no working key:
/// signing says so before the password, and a new key can be made. What was
/// signed before is still checked.
#[tokio::test]
async fn a_key_with_a_damaged_seal_is_replaced() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let first = sign(&who, b"one").await?;
    damage_the_seals(&handle).await?;
    let named = rows(&handle, "SELECT VALUE key_id FROM signing_key").await?;
    assert_eq!(named, [json!(server_key().id())]);

    let wrong = as_reviewed("a-page", Some("not the password"), None);
    let refused = signing::sign_bytes(&who, wrong, b"two").await;
    assert_eq!(refused.expect_err("damaged").code, "esign.key_elsewhere");
    let made = signing::generate(&who).await?;
    assert_ne!(made.id, first.key);
    assert_eq!(sign(&who, b"two").await?.key, made.id);
    signing::check(&who, &first.id, b"one").await?;
    // The one that works now is not replaced.
    let again = signing::generate(&who).await;
    assert_eq!(again.expect_err("it works").code, "esign.key_exists");
    Ok(())
}

/// An old server key that does not open the key that signs changes nothing and
/// is no success, and neither is a workspace with no key. A key nobody opens
/// any more is left out of the count, and does not stand in the way.
#[tokio::test]
async fn sealing_again_counts_what_the_new_server_key_opens() -> Result<()> {
    let (_db, empty_handle) = empty().await?;
    xlarge_module_esign::migrate(&empty_handle).await?;
    let none = signing::seal_again(&empty_handle, server_key(), totp_key()).await;
    assert_eq!(none.expect_err("no key").code, "esign.no_key");

    let (_db, handle, who) = ready().await?;
    let all = "SELECT * FROM signing_key ORDER BY id";
    let was = rows(&handle, all).await?;
    let wrong = signing::seal_again(&handle, &Key::generate(), totp_key()).await;
    assert_eq!(wrong.expect_err("unrelated").code, "esign.seal_wrong_key");
    assert_eq!(rows(&handle, all).await?, was);

    damage_the_seals(&handle).await?;
    signing::generate(&who).await?;
    for moved in [1, 0] {
        assert_eq!(
            signing::seal_again(&handle, server_key(), totp_key()).await?,
            SealedAgain {
                under_new: 1,
                moved,
                left: 1
            }
        );
    }
    Ok(())
}

#[tokio::test]
async fn concurrent_reseals_count_each_key_once() -> Result<()> {
    let (_db, handle, _who) = ready().await?;
    let (a, b) = tokio::join!(
        signing::seal_again(&handle, server_key(), totp_key()),
        signing::seal_again(&handle, server_key(), totp_key())
    );
    let (a, b) = (a?, b?);
    assert_eq!((a.under_new, b.under_new), (1, 1));
    assert_eq!(a.moved + b.moved, 1);
    Ok(())
}

/// A failed append prevents installation. Retrying makes a recorded key.
#[tokio::test]
async fn a_key_whose_entry_failed_is_still_in_the_chain() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    rows(
        &handle,
        "DEFINE EVENT OVERWRITE a_full_disk ON TABLE audit
             WHEN $event = 'CREATE' AND $after.action = 'esign.generate_key'
             THEN { THROW '{\"code\":\"test.full\"}' };
         RETURN []",
    )
    .await?;
    let _ = sign(&who, b"one")
        .await
        .expect_err("no entry, no signature");
    assert_eq!(signing::public_key(&who).await?.id, "the");
    rows(
        &handle,
        "REMOVE EVENT a_full_disk ON TABLE audit;
         UPDATE audit_open SET at = at - 2h;
         RETURN []",
    )
    .await?;
    let signed = sign(&who, b"one").await?;
    signing::check(&who, &signed.id, b"one").await?;
    let written = rows(
        &handle,
        "SELECT VALUE action FROM audit WHERE action IN ['esign.generate_key', 'esign.sign']
             ORDER BY seq",
    )
    .await?;
    assert_eq!(written, [json!("esign.generate_key"), json!("esign.sign")]);
    assert!(audit::verify(&handle).await?.is_whole());
    Ok(())
}
