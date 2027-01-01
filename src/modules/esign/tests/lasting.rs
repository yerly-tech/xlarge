//! A true signature keeps holding, whatever happens around it later. It looks
//! up its key's entry in the chain, so what could take that entry out of
//! sight is tried here. A takeout and a rename are in the server's walks.

use xlarge_module_esign::{published, signing};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::{audit, identity};

use crate::rules::{REPORT, empty, person};
use crate::two_ways::{OLD, from_before, past_the_rules, ready, rows, sign};

const PAGE: &[u8] = b"pH 7.1";

/// The page and the check with the document both say that it holds.
async fn holds(who: &Ctx, id: &str, bytes: &[u8], when: &str) {
    for answer in [
        signing::verify(who, id).await,
        published::check(who, id, bytes).await,
    ] {
        assert!(answer.is_ok(), "{when}: {:?}", answer.err());
    }
}

/// The person who signed takes another name, and then their account is
/// deleted. What they signed says the name it was signed with.
#[tokio::test]
async fn a_signature_outlives_its_signers_name_and_account() -> Result<()> {
    let (db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let report = signing::document(&handle, "report", REPORT).await?;
    let new = sign(&who, PAGE).await?;
    let reader = person(&db, &handle, "second@example.com").await?;
    rows(&handle, "UPDATE app_user SET name = 'Another Name'").await?;
    holds(&reader, &new.id, PAGE, "renamed").await;
    holds(&reader, OLD, &report, "renamed").await;
    identity::delete_account(&handle, who.actor()).await?;
    holds(&reader, &new.id, PAGE, "deleted").await;
    holds(&reader, OLD, &report, "deleted").await;
    let checked = signing::verify(&reader, &new.id).await?;
    assert_eq!(checked.signer_name, "Somebody");
    Ok(())
}

/// The lookups name an index of the chain. A server that is building it again
/// after an upgrade, or has lost it, reads the table and answers the same.
#[tokio::test]
async fn a_signature_holds_without_the_index_of_the_chain() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let report = signing::document(&handle, "report", REPORT).await?;
    let new = sign(&who, PAGE).await?;
    rows(
        &handle,
        "REMOVE INDEX audit_subject ON TABLE audit; RETURN []",
    )
    .await?;
    holds(&who, &new.id, PAGE, "no index").await;
    holds(&who, OLD, &report, "no index").await;
    // Enough entries that the build is still running when it is asked.
    past_the_rules(
        &handle,
        "FOR $i IN 0..5000 {
             CREATE audit SET seq = 1000 + $i, at = time::now(), actor = '', actor_email = '',
                 kind = 'user', action = 'other', tenant = 'acme', subject_kind = 'other',
                 subject_id = <string>$i, prev_hash = '', hash = ''
         }",
    )
    .await?;
    rows(
        &handle,
        "DEFINE INDEX audit_subject ON audit FIELDS subject_kind, subject_id CONCURRENTLY;
         RETURN []",
    )
    .await?;
    let building = rows(&handle, "INFO FOR INDEX audit_subject ON audit").await?;
    assert_ne!(building[0]["building"]["status"], "ready", "{building:?}");
    holds(&who, &new.id, PAGE, "being built").await;
    holds(&who, OLD, &report, "being built").await;
    Ok(())
}

/// The entry is written before the key. One whose key was never kept stands
/// in nobody's way: there is no key, the next try makes one, and it signs.
#[tokio::test]
async fn an_entry_whose_key_was_not_kept_is_only_an_entry() -> Result<()> {
    let (db, handle) = empty().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let who = person(&db, &handle, "analyst@example.com").await?;
    rows(
        &handle,
        "DEFINE EVENT a_full_disk ON TABLE signing_key WHEN $event = 'CREATE'
             THEN { THROW '{\"code\":\"test.full\"}' };
         RETURN []",
    )
    .await?;
    let stopped = signing::generate(&who).await.expect_err("not kept");
    assert_eq!(stopped.code, "test.full");
    let none = signing::public_key(&who).await.expect_err("no key");
    assert_eq!(none.code, "esign.no_key");
    rows(
        &handle,
        "REMOVE EVENT a_full_disk ON TABLE signing_key; RETURN []",
    )
    .await?;
    let made = signing::generate(&who).await?;
    assert_eq!(signing::public_key(&who).await?.id, made.id);
    let entries = rows(
        &handle,
        "SELECT VALUE subject_id FROM audit WHERE action = 'esign.generate_key' ORDER BY seq",
    )
    .await?;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1], made.id.as_str());
    assert!(audit::verify(&handle).await?.is_whole());
    Ok(())
}

/// A signature that holds is checked by a stranger too, who may read neither the
/// chain nor the keys.
#[tokio::test]
async fn a_stranger_is_told_the_same_as_a_member() -> Result<()> {
    let (db, _handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    let stranger = Ctx::stranger(&db, &xlarge_platform::files::Store::in_memory(), "acme").await?;
    holds(&stranger, &good.id, PAGE, "a stranger").await;
    let member = signing::verify(&who, &good.id).await?;
    let told = signing::verify(&stranger, &good.id).await?;
    assert_eq!(member.statement, told.statement);
    Ok(())
}
