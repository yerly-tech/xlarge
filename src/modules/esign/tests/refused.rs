//! Signatures that must be refused, each group beside one that holds. Every
//! row is written past the table's rules, as somebody with the database's own
//! password writes it, and asked for on the page (`signing::verify`) and with
//! the document in hand (`published::check`). The lines of text themselves are
//! in `src/halves/refused.rs`.

use std::time::{Duration, Instant};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair, ML_DSA_65_SIGNING,
    PqdsaKeyPair,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use xlarge_module_esign::model::Signature;
use xlarge_module_esign::{published, signing};
use xlarge_platform::audit;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::rules::REPORT;
use crate::two_ways::{
    OLD, OLD_SEED, TWO_WAYS, damage_the_seals, from_before, past_the_rules, ready, rows,
    server_key, sign,
};

const PAGE: &[u8] = b"pH 7.1";
const REFUSED: &str = "esign.does_not_hold";
/// Far above what any check takes, and far below what a person calls stuck.
const TOO_LONG: Duration = Duration::from_secs(20);
/// The order of P-384.
const ORDER: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf\
                     581a0db248b0a77aecec196accc52973";

/// What the page and the check with the document say of one signature: the
/// code of the refusal, or nothing when it holds.
async fn asked(who: &Ctx, id: &str, bytes: &[u8]) -> [Option<String>; 2] {
    let start = Instant::now();
    let answers = [
        signing::verify(who, id).await.err().map(|err| err.code),
        published::check(who, id, bytes)
            .await
            .err()
            .map(|err| err.code),
    ];
    assert!(start.elapsed() < TOO_LONG, "{:?}", start.elapsed());
    answers.map(|code| code.map(|code| code.to_string()))
}

fn both(code: &str) -> [Option<String>; 2] {
    [Some(code.to_owned()), Some(code.to_owned())]
}

/// A signature with a copy of its row, to be changed and put back.
struct Row<'a> {
    handle: &'a Handle,
    who: &'a Ctx,
    id: String,
    bytes: Vec<u8>,
}

impl<'a> Row<'a> {
    async fn keep(handle: &'a Handle, who: &'a Ctx, id: &str, bytes: &[u8]) -> Result<Row<'a>> {
        past_the_rules(
            handle,
            &format!(
                "DEFINE TABLE IF NOT EXISTS put_by SCHEMALESS;
                 CREATE type::record('put_by', '{id}') SET
                     row = (SELECT * FROM ONLY type::record('signature', '{id}'))"
            ),
        )
        .await?;
        let row = Row {
            handle,
            who,
            id: id.into(),
            bytes: bytes.into(),
        };
        row.holds().await;
        Ok(row)
    }

    async fn write(&self, change: &str, to: &str) -> Result<()> {
        self.handle
            .conn()
            .query(format!(
                "OPTION IMPORT; UPDATE type::record('signature', $id) SET {change}"
            ))
            .bind(("id", self.id.clone()))
            .bind(("to", to.to_owned()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)
            .map(|_| ())
    }

    async fn put_back(&self) -> Result<()> {
        let id = &self.id;
        past_the_rules(
            self.handle,
            &format!(
                "UPDATE type::record('signature', '{id}')
                     CONTENT (SELECT VALUE row FROM ONLY type::record('put_by', '{id}'))"
            ),
        )
        .await
    }

    async fn holds(&self) {
        let answers = asked(self.who, &self.id, &self.bytes).await;
        assert_eq!(answers, [None, None], "as it was signed");
    }

    /// With this change, where `$to` is the text, nobody is told it holds.
    /// Put back, it holds.
    async fn refuses(&self, change: &str, to: &str) -> Result<()> {
        self.write(change, to).await?;
        let shown: String = to.chars().take(200).collect();
        assert_eq!(
            asked(self.who, &self.id, &self.bytes).await,
            both(REFUSED),
            "{change}: {shown}"
        );
        self.put_back().await?;
        self.holds().await;
        Ok(())
    }
}

/// Both private halves of a key the server can open.
async fn private_of(handle: &Handle, key: &str) -> Result<String> {
    let sealed = rows(
        handle,
        &format!("SELECT VALUE private_sealed FROM type::record('signing_key', '{key}')"),
    )
    .await?;
    let opened = server_key().open(sealed[0].as_str().expect("sealed"))?;
    Ok(String::from_utf8(opened).expect("a line of text"))
}

fn halves(line: &str) -> [&str; 2] {
    let (a, b) = line.split_once(' ').expect("two halves");
    [a, b]
}

fn bytes_of(half: &str) -> Vec<u8> {
    let (_, text) = half.split_once(':').expect("a name");
    STANDARD.decode(text).expect("base64")
}

fn line(ecdsa: &[u8], ml_dsa: &[u8]) -> String {
    format!(
        "ecdsa-p384-sha384:{} ml-dsa-65:{}",
        STANDARD.encode(ecdsa),
        STANDARD.encode(ml_dsa)
    )
}

/// A true signature of any text, by somebody who has the private halves.
fn signed_by(private: &str, text: &str) -> String {
    let [a, b] = halves(private).map(bytes_of);
    let ecdsa = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &a)
        .expect("a private half")
        .sign(&SystemRandom::new(), text.as_bytes())
        .expect("signed");
    let pair = PqdsaKeyPair::from_pkcs8(&ML_DSA_65_SIGNING, &b).expect("a private half");
    let mut ml_dsa = vec![0; ML_DSA_65_SIGNING.signature_len()];
    pair.sign(text.as_bytes(), &mut ml_dsa).expect("signed");
    line(ecdsa.as_ref(), &ml_dsa)
}

/// A key made outside the server: its public line and its private line.
fn own_key() -> (String, String) {
    let a = EcdsaKeyPair::generate(&ECDSA_P384_SHA384_FIXED_SIGNING).expect("a key");
    let b = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).expect("a key");
    (
        line(a.public_key().as_ref(), b.public_key().as_ref()),
        line(
            a.to_pkcs8v1().expect("a private half").as_ref(),
            b.to_pkcs8v1().expect("a private half").as_ref(),
        ),
    )
}

/// Put a key in the table without the server: it opens with no server key.
async fn write_key(handle: &Handle, id: &str, public: &str) -> Result<()> {
    past_the_rules(
        handle,
        &format!(
            "CREATE type::record('signing_key', '{id}') SET algorithm = '{TWO_WAYS}',
                 public_key = '{public}', private_sealed = 'none', key_id = '0123456789abcdef'"
        ),
    )
    .await
}

/// Write a signature's row, as it stands in `row`, into a workspace.
async fn write_row(handle: &Handle, row: &Signature) -> Result<()> {
    past_the_rules(
        handle,
        &format!(
            "CREATE type::record('signature', '{}') SET company = company:the,
                 document_kind = '{}', document_id = '{}', digest = '{}', sig = '{}',
                 signer = type::record('app_user', '{}'), signer_name = '{}', meaning = '{}',
                 at = <datetime>'{}', chain = '{}', kind = '{}', algorithm = '{}',
                 digest_algorithm = '{}', signing_key = type::record('signing_key', '{}')",
            row.id,
            row.document_kind,
            row.document_id,
            row.digest,
            row.signature,
            row.signer,
            row.signer_name,
            row.meaning,
            row.at.to_rfc3339(),
            row.chain,
            row.kind,
            row.algorithm,
            row.digest_algorithm,
            row.key,
        ),
    )
    .await
}

async fn statement_of(who: &Ctx, id: &str) -> Result<String> {
    Ok(signing::verify(who, id)
        .await?
        .statement
        .expect("what was signed"))
}

#[tokio::test]
async fn a_half_missing_empty_doubled_swapped_or_of_another_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    let elsewhere = sign(&who, b"pH 7.2").await?;
    // The same page signed once more, with the same key.
    let again = sign(&who, PAGE).await?;
    // And with the key that comes after it.
    damage_the_seals(&handle).await?;
    signing::generate(&who).await?;
    let foreign = sign(&who, PAGE).await?;
    assert_ne!(foreign.key, good.key);
    assert_eq!(asked(&who, &foreign.id, PAGE).await, [None, None]);

    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    let [a, b] = halves(&good.signature);
    let mut bad = vec![
        String::new(),
        a.to_owned(),
        b.to_owned(),
        format!("{a} "),
        format!(" {b}"),
        format!("{a} ml-dsa-65:"),
        format!("ecdsa-p384-sha384: {b}"),
        format!("{b} {a}"),
        format!("{a} {a}"),
        format!("{b} {b}"),
        format!("{a} {b} {b}"),
        format!("{a} {a} {b}"),
        line(&bytes_of(b), &bytes_of(a)),
    ];
    for other in [&elsewhere, &again, &foreign] {
        let [other_a, other_b] = halves(&other.signature);
        bad.push(format!("{other_a} {b}"));
        bad.push(format!("{a} {other_b}"));
        bad.push(other.signature.clone());
    }
    for signature in bad {
        row.refuses("sig = $to", &signature).await?;
    }
    // Its own text, named as the other key's.
    row.refuses(
        "signing_key = type::record('signing_key', $to)",
        &foreign.key,
    )
    .await?;
    // And no other document's bytes.
    let other = published::check(&who, &good.id, b"pH 7.2").await;
    assert_eq!(other.expect_err("another document").code, REFUSED);
    Ok(())
}

/// A public key of two halves from two keys: put in the place of the key's
/// own, or as a key of its own under its true id. A half signed by each of the
/// two is no signature, as each half signs the id of its whole key.
#[tokio::test]
async fn a_public_key_of_halves_from_two_keys_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let one = sign(&who, PAGE).await?;
    let one_public = signing::public_key(&who).await?.public_key;
    damage_the_seals(&handle).await?;
    let two_public = signing::generate(&who).await?.public_key;
    let two = sign(&who, PAGE).await?;
    let row = Row::keep(&handle, &who, &one.id, PAGE).await?;

    let ([one_a, one_b], [two_a, two_b]) = (halves(&one_public), halves(&two_public));
    let ([sig_a, _], [_, sig_b]) = (halves(&one.signature), halves(&two.signature));
    for mixed in [format!("{one_a} {two_b}"), format!("{two_a} {one_b}")] {
        let id = signing::digest(mixed.as_bytes());
        write_key(&handle, &id, &mixed).await?;
        row.refuses("signing_key = type::record('signing_key', $to)", &id)
            .await?;
        let named = format!("sig = $to, signing_key = type::record('signing_key', '{id}')");
        row.refuses(&named, &format!("{sig_a} {sig_b}")).await?;
        // In the place of the key's own public half, under the key's own id.
        let place = |public: &str| {
            format!(
                "UPDATE type::record('signing_key', '{}') SET public_key = '{public}'",
                one.key
            )
        };
        past_the_rules(&handle, &place(&mixed)).await?;
        assert_eq!(asked(&who, &one.id, PAGE).await, both(REFUSED));
        past_the_rules(&handle, &place(&one_public)).await?;
        row.holds().await;
    }
    Ok(())
}

/// Two workspaces: what one signed is no signature in the other, under the
/// key it names, which is not there, or under the other's own.
#[tokio::test]
async fn a_signature_brought_from_another_workspace_is_refused() -> Result<()> {
    let (_db_a, _handle_a, who_a) = ready().await?;
    let (_db_b, handle_b, who_b) = ready().await?;
    let theirs = sign(&who_a, PAGE).await?;
    let ours = sign(&who_b, PAGE).await?;
    let mut brought = theirs.clone();
    write_row(&handle_b, &brought).await?;
    assert_eq!(asked(&who_b, &brought.id, PAGE).await, both(REFUSED));
    brought.id = "01UNDEROURKEY".into();
    brought.key = ours.key.clone();
    write_row(&handle_b, &brought).await?;
    assert_eq!(asked(&who_b, &brought.id, PAGE).await, both(REFUSED));

    let row = Row::keep(&handle_b, &who_b, &ours.id, PAGE).await?;
    row.refuses("sig = $to", &theirs.signature).await?;
    assert_eq!(asked(&who_a, &theirs.id, PAGE).await, [None, None]);
    Ok(())
}

/// The same, with the other workspace's public key brought along.
#[tokio::test]
async fn a_signature_brought_with_its_key_from_another_workspace_is_refused() -> Result<()> {
    let (_db_a, _handle_a, who_a) = ready().await?;
    let (_db_b, handle_b, who_b) = ready().await?;
    let theirs = sign(&who_a, PAGE).await?;
    let ours = sign(&who_b, PAGE).await?;
    assert_eq!(asked(&who_b, &ours.id, PAGE).await, [None, None]);
    let public = signing::public_key(&who_a).await?;
    write_key(&handle_b, &public.id, &public.public_key).await?;
    write_row(&handle_b, &theirs).await?;
    assert_eq!(asked(&who_b, &theirs.id, PAGE).await, both(REFUSED));
    Ok(())
}

/// A key this workspace never made, and a signature made with it outside the
/// server, for a document and a person of the writer's choosing.
#[tokio::test]
async fn a_signature_by_a_key_the_workspace_never_made_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    assert_eq!(asked(&who, &good.id, PAGE).await, [None, None]);
    let (public, private) = own_key();
    let key = signing::digest(public.as_bytes());
    write_key(&handle, &key, &public).await?;
    let mut made = good.clone();
    made.id = "01MADEOUTSIDE".into();
    made.key = key.clone();
    made.digest = signing::digest(b"pH 9.9");
    made.meaning = "approved".into();
    // Keep the private id digests consistent with the new signature id.
    // The missing generation entry must be the only reason for refusal.
    let scoped = |id: &str, owner: &str| signing::digest(format!("{id}\n{owner}").as_bytes());
    let text = statement_of(&who, &good.id)
        .await?
        .replace(
            &scoped(&good.id, &good.signer),
            &scoped(&made.id, &made.signer),
        )
        .replace(&scoped(&good.id, "the"), &scoped(&made.id, "the"))
        .replace(&good.id, &made.id)
        .replace(&good.key, &key)
        .replace(&good.digest, &made.digest)
        .replace("\"reviewed\"", "\"approved\"");
    made.signature = signed_by(&private, &text);
    write_row(&handle, &made).await?;
    assert_eq!(asked(&who, &made.id, b"pH 9.9").await, both(REFUSED));
    Ok(())
}

#[tokio::test]
async fn a_signature_renamed_to_or_from_the_single_way_is_refused() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let report = signing::document(&handle, "report", REPORT).await?;
    let new = signing::sign_bytes(
        &who,
        crate::rules::as_reviewed(REPORT, Some("a long enough password"), None),
        &report,
    )
    .await?;
    let old = signing::get(&who, OLD).await?;

    let row = Row::keep(&handle, &who, &new.id, &report).await?;
    let single = "signing_key = NONE, digest_algorithm = NONE, algorithm = NONE";
    let [a, b] = halves(&new.signature);
    let bare = |half: &str| half.split_once(':').expect("a name").1.to_owned();
    row.refuses(&format!("{single}, sig = $to"), &new.signature)
        .await?;
    row.refuses(&format!("{single}, sig = $to"), &bare(a))
        .await?;
    row.refuses(&format!("{single}, sig = $to"), &bare(b))
        .await?;
    for change in [
        "algorithm = NONE",
        "algorithm = 'ed25519'",
        "algorithm = 'ed25519', signing_key = signing_key:the",
        "algorithm = 'ed25519', signing_key = NONE",
        "algorithm = 'ecdsa-p384-sha384'",
        "algorithm = 'ml-dsa-65'",
        "algorithm = 'ECDSA-P384-SHA384+ML-DSA-65'",
        "algorithm = 'ecdsa-p384-sha384+ml-dsa-65 '",
        "algorithm = 'ml-dsa-65+ecdsa-p384-sha384'",
        "algorithm = ''",
        "algorithm = '+'",
        "digest_algorithm = 'sha1'",
        "digest_algorithm = 'SHA256'",
        "digest_algorithm = ''",
    ] {
        row.refuses(change, "").await?;
    }

    let row = Row::keep(&handle, &who, OLD, &report).await?;
    let two = format!("algorithm = '{TWO_WAYS}', digest_algorithm = 'sha256'");
    let named = format!("{two}, signing_key = type::record('signing_key', $to)");
    row.refuses(&two, "").await?;
    row.refuses(&named, &new.key).await?;
    let dressed = format!(
        "ecdsa-p384-sha384:{} ml-dsa-65:{}",
        old.signature, old.signature
    );
    for signature in [dressed, format!("ed25519:{}", old.signature)] {
        row.refuses(&format!("{two}, sig = $to"), &signature)
            .await?;
        row.refuses("sig = $to", &signature).await?;
    }
    Ok(())
}

/// A new signature renamed to the single way, with any sixty-four bytes in the
/// place of its own. The check with the document refuses it, and so must the
/// page, whose reader has no document to give.
#[tokio::test]
async fn any_sixty_four_bytes_named_as_the_single_way_are_refused() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let report = signing::document(&handle, "report", REPORT).await?;
    assert_eq!(asked(&who, OLD, &report).await, [None, None]);
    let new = sign(&who, PAGE).await?;
    let row = Row::keep(&handle, &who, &new.id, PAGE).await?;
    row.refuses(
        "signing_key = NONE, digest_algorithm = NONE, algorithm = NONE, meaning = 'approved',
             signer_name = 'Somebody Else', sig = $to",
        &STANDARD.encode([1; 64]),
    )
    .await
}

/// What a signature from before covers: the document's own bytes, and nothing
/// that is said beside them. The check with the document says no more.
#[tokio::test]
async fn one_from_before_is_of_its_documents_bytes_and_no_others() -> Result<()> {
    let (_db, handle, who) = from_before().await?;
    xlarge_module_esign::migrate(&handle).await?;
    let report = signing::document(&handle, "report", REPORT).await?;
    let row = Row::keep(&handle, &who, OLD, &report).await?;
    let old = signing::get(&who, OLD).await?;
    let pair = Ed25519KeyPair::from_seed_unchecked(&OLD_SEED).expect("a seed");
    assert_eq!(old.signature, STANDARD.encode(pair.sign(&report).as_ref()));
    let another = STANDARD.encode(pair.sign(PAGE).as_ref());
    for (change, to) in [
        ("sig = $to", another),
        ("sig = $to", STANDARD.encode([0; 64])),
        ("digest = $to", signing::digest(PAGE)),
    ] {
        row.write(change, &to).await?;
        let [_, check] = asked(&who, OLD, &report).await;
        assert_eq!(check.as_deref(), Some(REFUSED), "{change}: {to}");
        row.put_back().await?;
        row.holds().await;
    }
    // Who, when and with which meaning were never signed, so a change of them
    // is not noticed here. A signature made two ways has them in its statement.
    for (change, to) in [
        ("signer_name = $to", "Somebody Else"),
        ("meaning = $to", "approved"),
        ("at = <datetime>$to", "2020-01-01T00:00:00Z"),
        ("document_id = $to", "another-report"),
    ] {
        row.write(change, to).await?;
        row.holds().await;
        row.put_back().await?;
    }
    for signature in [
        old.signature.trim_end_matches('=').to_owned(),
        format!("{}\n", old.signature),
        String::new(),
    ] {
        row.refuses("sig = $to", &signature).await?;
    }
    Ok(())
}

/// `(r, n - s)` in the place of `(r, s)`: ECDSA itself lets it hold, for the
/// same statement. Nothing takes the text of a signature for the only one:
/// the entry in the chain names its id, its digest and its key, and a document
/// may be signed again.
#[tokio::test]
async fn the_other_ecdsa_value_holds_and_nothing_counts_on_the_text() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    let [a, b] = halves(&good.signature).map(bytes_of);
    let (r, s) = a.split_at(48);
    let order = hex::decode(ORDER).expect("hex");
    let mut other = vec![0; 48];
    let mut borrow = 0;
    for at in (0..48).rev() {
        let value = i32::from(order[at]) - i32::from(s[at]) - borrow;
        other[at] = u8::try_from(value.rem_euclid(256)).expect("a byte");
        borrow = i32::from(value < 0);
    }
    for zero_or_large in [
        [&[0; 48], s].concat(),
        [r, &[0; 48]].concat(),
        [&order[..], s].concat(),
        [r, &order[..]].concat(),
        [r, s, &[0]].concat(),
    ] {
        row.refuses("sig = $to", &line(&zero_or_large, &b)).await?;
    }
    let twin = line(&[r, &other].concat(), &b);
    assert_ne!(twin, good.signature);
    row.write("sig = $to", &twin).await?;
    row.holds().await;
    let checked = published::check(&who, &good.id, PAGE).await?;
    assert_eq!(checked.signature, twin);
    assert!(audit::verify(&handle).await?.is_whole());
    let entry = rows(&handle, "SELECT * FROM audit WHERE action = 'esign.sign'").await?;
    let entry = Value::from(entry).to_string();
    assert!(entry.contains(&good.id) && entry.contains(&good.digest));
    assert!(!entry.contains(&STANDARD.encode(&a)));
    // The same page is signed once more, beside it.
    let again = sign(&who, PAGE).await?;
    assert_eq!(asked(&who, &again.id, PAGE).await, [None, None]);
    // It is of this page and of no other, as the first was.
    let wrong = published::check(&who, &good.id, b"pH 7.2").await;
    assert_eq!(wrong.expect_err("another document").code, REFUSED);
    Ok(())
}

/// Signed with the workspace's own key, but another text than the one the
/// fields make: the same fields in another order, one of them twice, with
/// blanks, or with letters written as escapes.
#[tokio::test]
async fn a_statement_that_says_the_same_in_another_text_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    let private = private_of(&handle, &good.key).await?;
    let text = statement_of(&who, &good.id).await?;
    let inside = text.trim_start_matches('{').trim_end_matches('}');
    let fields: Vec<&str> = inside.split(",\"").collect();
    let mut turned = fields.clone();
    turned.reverse();
    let turned: Vec<String> = turned
        .iter()
        .map(|field| format!("\"{}", field.trim_start_matches('"')))
        .collect();
    let others = [
        format!("{{{}}}", turned.join(",")),
        text.replacen('{', "{\"meaning\":\"approved\",", 1),
        text.replacen('}', ",\"meaning\":\"reviewed\"}", 1),
        text.replacen('}', ",\"meaning\":\"approved\"}", 1),
        text.replacen(':', ": ", 1),
        format!("{text}\n"),
        format!(" {text}"),
        format!("\u{feff}{text}"),
        text.replacen("Somebody", "\\u0053omebody", 1),
        text.replacen("\"companyName\":null,", "", 1),
        text.replacen("xlarge-signature/2", "xlarge-signature/1", 1),
        text.replacen("documentId", "document_id", 1),
        String::new(),
        "{}".into(),
        // The document itself, as a signature from before is over.
        String::from_utf8_lossy(PAGE).into_owned(),
        good.digest.clone(),
    ];
    let same: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(
        serde_json::from_str::<Value>(&others[0]).expect("json"),
        same
    );
    for other in others {
        assert_ne!(other, text);
        row.refuses("sig = $to", &signed_by(&private, &other))
            .await?;
    }
    // Signed here in the same way, the text itself holds.
    row.write("sig = $to", &signed_by(&private, &text)).await?;
    row.holds().await;
    Ok(())
}

/// One name in its two Unicode forms, and names that only look the same.
#[tokio::test]
async fn a_name_in_another_unicode_form_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    for (name, others) in [
        (
            "Andr\u{e9}",
            ["Andre\u{301}", "Andre", "ANDR\u{c9}", "Andr\u{e9}\u{200b}"],
        ),
        (
            "Andre\u{301}",
            [
                "Andr\u{e9}",
                "Andre",
                "Andre\u{301}\u{301}",
                "\u{410}ndre\u{301}",
            ],
        ),
    ] {
        rows(&handle, &format!("UPDATE app_user SET name = '{name}'")).await?;
        let page = format!(r#"{{"companyName":"{name}"}}"#).into_bytes();
        let good = sign(&who, &page).await?;
        assert_eq!(good.signer_name, name);
        assert_eq!(good.company_name.as_deref(), Some(name));
        let row = Row::keep(&handle, &who, &good.id, &page).await?;
        for other in others {
            row.refuses("signer_name = $to", other).await?;
            row.refuses("company_name = $to", other).await?;
        }
    }
    Ok(())
}

/// The fields stand beside each other in what is signed. Text taken from the
/// end of one and put at the start of the next, or written to look like the
/// end of one and the start of the next, is another statement.
#[tokio::test]
async fn text_moved_from_one_field_to_its_neighbour_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let page = br#"{"companyName":"Water Works"}"#;
    let good = sign(&who, page).await?;
    let row = Row::keep(&handle, &who, &good.id, page).await?;
    for (change, to) in [
        ("document_id = 'a-pageWater', company_name = $to", "Works"),
        ("document_id = 'a-', company_name = $to", "pageWater Works"),
        (
            "company_name = 'Water', signer_name = $to",
            " WorksSomebody",
        ),
        (
            "company_name = 'Water WorksSome', signer_name = $to",
            "body",
        ),
        ("signer_name = 'Somebodyreviewed', meaning = $to", ""),
        ("signer_name = company_name, company_name = $to", "Somebody"),
        ("document_kind = document_id, document_id = $to", "report"),
        (
            "document_id = $to",
            "a-page\",\"companyName\":\"Water Works",
        ),
        (
            "company_name = $to",
            "Water Works\",\"signerName\":\"Somebody",
        ),
        (
            "company_name = $to, signer_name = ''",
            "Water Works\",\"signerName\":\"Somebody\",\"meaning\":\"reviewed",
        ),
        ("signer_name = $to", "Somebody\",\"meaning\":\"reviewed"),
        ("signer_name = $to", "Somebody\\"),
        ("signer_name = $to", "Somebody\0"),
        ("company_name = NONE", ""),
        ("company_name = $to", ""),
        ("company_name = $to", "null"),
    ] {
        row.refuses(change, to).await?;
    }
    // With no company at all, a word for nothing is not nothing.
    let good = sign(&who, PAGE).await?;
    assert_eq!(good.company_name, None);
    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    for to in ["", "null", " "] {
        row.refuses("company_name = $to", to).await?;
    }
    // Quotes and strokes in a name that was signed so are only letters.
    let name = "Water \"Works\\\",\"meaning\":\"approved";
    let page = serde_json::to_vec(&serde_json::json!({ "companyName": name })).expect("json");
    let good = sign(&who, &page).await?;
    assert_eq!(good.company_name.as_deref(), Some(name));
    Row::keep(&handle, &who, &good.id, &page).await?;
    Ok(())
}

#[tokio::test]
async fn a_changed_date_name_digest_key_or_number_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    for (change, to) in [
        ("at = at + 1ns", String::new()),
        ("at = at - 1ns", String::new()),
        ("at = at + 1h", String::new()),
        ("at = at - 365d", String::new()),
        ("at = <datetime>$to", "9999-12-31T23:59:59Z".into()),
        ("at = <datetime>$to", "0001-01-01T00:00:00Z".into()),
        ("signer_name = $to", "Somebody Else".into()),
        ("signer_name = $to", "somebody".into()),
        ("signer_name = $to", "Somebody ".into()),
        ("signer_name = $to", String::new()),
        ("meaning = $to", "authored".into()),
        ("meaning = $to", "Reviewed".into()),
        ("document_kind = $to", "certificate".into()),
        ("document_id = $to", "a-page ".into()),
        ("document_id = $to", "A-page".into()),
        ("digest = $to", signing::digest(b"pH 7.2")),
        ("digest = $to", good.digest.to_uppercase()),
        ("digest = $to", good.digest[..63].into()),
        ("digest = $to", String::new()),
        (
            "signing_key = type::record('signing_key', $to)",
            good.key.to_uppercase(),
        ),
        (
            "signing_key = type::record('signing_key', $to)",
            "x".repeat(1_000_000),
        ),
    ] {
        row.refuses(change, &to).await?;
    }
    // The same row under another number is another signature.
    let mut copy = good.clone();
    copy.id = "01ANOTHERNUMBER".into();
    write_row(&handle, &copy).await?;
    assert_eq!(asked(&who, &copy.id, PAGE).await, both(REFUSED));
    // The same row under its own number, written the same way, holds.
    past_the_rules(
        &handle,
        &format!("DELETE type::record('signature', '{}')", good.id),
    )
    .await?;
    write_row(&handle, &good).await?;
    row.holds().await;
    Ok(())
}

/// The kind of a signature is on the public page, where a qualified one says
/// so, and this server makes none.
#[tokio::test]
async fn a_signature_called_qualified_afterwards_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    row.refuses("kind = $to", "qualified").await
}

/// The account that signed is in the row beside the name. Two people may have
/// one name, and the signature is one person's.
#[tokio::test]
async fn a_signature_given_to_another_account_is_refused() -> Result<()> {
    let (db, handle, who) = ready().await?;
    let second = crate::rules::person(&db, &handle, "second@example.com").await?;
    let good = sign(&who, PAGE).await?;
    assert_eq!(good.signer, who.actor());
    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    row.refuses("signer = type::record('app_user', $to)", second.actor())
        .await
}

#[tokio::test]
async fn a_signature_moved_to_another_company_is_refused() -> Result<()> {
    let (db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    let stranger = Ctx::stranger(&db, &xlarge_platform::files::Store::in_memory(), "acme").await?;
    let row = Row::keep(&handle, &stranger, &good.id, PAGE).await?;
    row.refuses("company = type::record('company', $to)", "another")
        .await
}

#[tokio::test]
async fn very_long_and_odd_input_is_refused_in_time() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let good = sign(&who, PAGE).await?;
    for id in [
        String::new(),
        " ".into(),
        "\0".into(),
        "x".repeat(5_000_000),
        "\u{1F58B}".repeat(1000),
        format!("{}x", good.id),
        good.id[1..].into(),
        good.id.to_lowercase(),
        format!("{}\0", good.id),
        "' OR true --".into(),
        format!("{}'); DELETE signature; --", good.id),
        "the".into(),
        "[1, 2]".into(),
        "{ id: 1 }".into(),
        "..".into(),
        format!("signing_key:{}", good.key),
        "../../etc".into(),
    ] {
        let shown: String = id.chars().take(60).collect();
        for code in asked(&who, &id, PAGE).await {
            let code = code.unwrap_or_else(|| panic!("found: {shown:?}"));
            assert_eq!(code, "esign.no_such_signature", "{shown:?}");
        }
    }
    let row = Row::keep(&handle, &who, &good.id, PAGE).await?;
    for signature in [
        "A".repeat(5_000_000),
        " ".repeat(5_000_000),
        format!("{}{}", good.signature, " ".repeat(5_000_000)),
        format!("{} ", good.signature).repeat(1000),
        "\u{1F58B}".repeat(1_000_000),
        good.signature.replace(' ', "\n"),
        good.signature.replace(' ', "  "),
        format!("{}\n", good.signature),
        format!("{}=", good.signature),
        format!("{}\0", good.signature),
    ] {
        row.refuses("sig = $to", &signature).await?;
    }
    for field in ["signer_name", "company_name", "document_id", "meaning"] {
        let change = format!("{field} = $to");
        row.refuses(&change, &"\u{1F58B}".repeat(500_000)).await?;
    }
    // A long document and an empty one are documents, and each is its own.
    for document in [vec![b'x'; 20_000_000], Vec::new(), vec![0xff; 3]] {
        let signed = sign(&who, &document).await?;
        assert_eq!(asked(&who, &signed.id, &document).await, [None, None]);
        let wrong = published::check(&who, &signed.id, PAGE).await;
        assert_eq!(wrong.expect_err("another document").code, REFUSED);
    }
    Ok(())
}
