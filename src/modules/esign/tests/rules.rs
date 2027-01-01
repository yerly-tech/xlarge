//! The key, the digest and the chain (spec 098, decisions 1, 2 and 4).
//!
//! A report comes from a fake report source: esign signs whatever bytes the
//! wired source answers, and never names a vertical (spec 207 step 3.2). A
//! vertical's real reports are signed in that vertical's own tests.

use std::sync::{Arc, Once, OnceLock};

use aws_lc_rs::signature::{
    ECDSA_P384_SHA384_FIXED, ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, KeyPair, ML_DSA_65,
    ML_DSA_65_SIGNING, PqdsaKeyPair,
};
use base64::Engine;
use xlarge_module_esign::matrix;
use xlarge_module_esign::model::{Grant, Sign};
use xlarge_module_esign::reports::{self, Answer, ReportSource};
use xlarge_module_esign::signing;
use xlarge_platform::agents::{self, Settings};
use xlarge_platform::audit;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant;

const PASSWORD: &str = "a long enough password";

/// The one report the fake source has.
pub(crate) const REPORT: &str = "well-water";
/// A subject whose source is down: not a missing report.
const DOWN: &str = "source-down";

/// A vertical's report source, in memory.
struct FakeReports;

impl ReportSource for FakeReports {
    fn lines<'a>(&'a self, _handle: &'a Handle, subject: &'a str) -> Answer<'a, Vec<u8>> {
        Box::pin(async move {
            match subject {
                REPORT => serde_json::to_vec(&serde_json::json!({
                    "subject": subject,
                    "companyName": "Water Works",
                    "rows": [{ "parameter": "pH", "value": "7.1" }],
                }))
                .map_err(|_| AppError::internal("fake.unwritten")),
                DOWN => Err(AppError::internal("fake.down")),
                _ => Err(AppError::not_found("fake.no_such_report")),
            }
        })
    }

    /// One frozen certificate, and no other frozen document of any kind.
    fn frozen<'a>(
        &'a self,
        _handle: &'a Handle,
        kind: &'a str,
        subject: &'a str,
    ) -> Answer<'a, Vec<u8>> {
        Box::pin(async move {
            match (kind, subject) {
                ("certificate", CERTIFICATE) => Ok(b"COA-1: pH 7.1, frozen".to_vec()),
                _ => Err(AppError::not_found("fake.no_such_document")),
            }
        })
    }
}

/// The one frozen certificate the fake source keeps.
const CERTIFICATE: &str = "COA-1";

static FAKE: FakeReports = FakeReports;

pub(crate) fn totp_key() -> &'static Key {
    static KEY: OnceLock<Key> = OnceLock::new();
    KEY.get_or_init(Key::generate)
}

fn arm() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        agents::configure(Settings {
            sealing: Some(Arc::new(Key::generate())),
            cloud_closed: true,
            local: vec![],
            company: None,
        });
        second_step::serve(second_step::Served {
            key: || Some(totp_key()),
            everybody: || false,
            issuer: || "Yerly".into(),
        });
        assert!(reports::wire(&FAKE), "the source is wired once");
    });
}

pub(crate) struct Desk {
    pub(crate) db: Db,
    pub(crate) handle: Handle,
    report: String,
}

pub(crate) async fn person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    person_as(db, handle, email, Role::Manager).await
}

async fn person_as(db: &Db, handle: &Handle, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: "Somebody".into(),
            role,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    signed_in(db, email).await
}

pub(crate) fn grant_role(kind: &str, meaning: &str, role: &str) -> Grant {
    Grant {
        document_kind: kind.into(),
        meaning: meaning.into(),
        role: Some(role.into()),
        user: None,
    }
}

async fn signed_in(db: &Db, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(
        &db.tenant(&TenantId::parse("acme")?).await?,
        email,
        PASSWORD,
    )
    .await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

/// The bytes of one part of a line, `<name>:<base64>`.
fn part(line: &str, name: &str) -> Vec<u8> {
    let text = line
        .split(' ')
        .find_map(|part| part.strip_prefix(name)?.strip_prefix(':'))
        .expect(name);
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .expect("base64")
}

/// A workspace with nobody in it and no table of this module.
pub(crate) async fn empty() -> Result<(Db, Handle)> {
    arm();
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok((db, handle))
}

/// One workspace, one manager with the right to sign a report as reviewed,
/// and the fake source's one report.
pub(crate) async fn ready() -> Result<Desk> {
    let (db, handle) = empty().await?;
    xlarge_module_esign::migrate(&handle).await?;
    xlarge_module_esign::extend(&handle).await?;

    let analyst = person(&db, &handle, "analyst@example.com").await?;
    matrix::grant(&analyst, grant_role("report", "reviewed", "manager")).await?;
    Ok(Desk {
        db,
        handle,
        report: REPORT.into(),
    })
}

pub(crate) fn as_reviewed(report: &str, password: Option<&str>, code: Option<&str>) -> Sign {
    Sign {
        document_kind: "report".into(),
        document_id: report.into(),
        meaning: "reviewed".into(),
        password: password.map(str::to_string),
        app_code: code.map(str::to_string),
    }
}

async fn kept_refused(handle: &Handle, statement: &str) -> Result<()> {
    let err = handle
        .conn()
        .query(statement)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err(statement);
    assert_eq!(err.code, "esign.kept", "{statement}");
    Ok(())
}

/// The private half is sealed, a reviewed report's digest changes when a
/// byte does, the chain holds the signature, and the public key checks it.
#[tokio::test]
async fn a_signed_report_keeps_its_digest_and_its_chain() -> Result<()> {
    let desk = ready().await?;
    let signer = signed_in(&desk.db, "analyst@example.com").await?;
    let made = signing::generate(&signer).await?;
    assert_eq!(made.algorithm, "ecdsa-p384-sha384+ml-dsa-65");
    let again = signing::generate(&signer).await.expect_err("one key");
    assert_eq!(again.code, "esign.key_exists");

    let mut stored = desk
        .handle
        .conn()
        .query("SELECT public_key, private_sealed FROM type::record('signing_key', $id)")
        .bind(("id", made.id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = stored.take(0).map_err(AppError::from)?;
    let row = rows.first().expect("the key");
    let private_sealed = row["private_sealed"].as_str().expect("sealed");
    let public_key = row["public_key"].as_str().expect("public");
    let sealing = agents::settings()
        .sealing
        .as_ref()
        .expect("the sealing key");
    let opened = sealing.open(private_sealed)?;
    let opened = String::from_utf8(opened).expect("a line of text");
    assert_eq!(public_key, made.public_key);
    let halves = [
        part(&opened, "ecdsa-p384-sha384"),
        part(&opened, "ml-dsa-65"),
    ];
    for half in &halves {
        let clear = base64::engine::general_purpose::STANDARD.encode(half);
        assert!(
            !private_sealed.contains(&hex::encode(half)) && !private_sealed.contains(&clear),
            "a private half is in the table in the clear"
        );
    }
    let restored = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &halves[0])
        .expect("the opened half");
    assert_eq!(
        restored.public_key().as_ref(),
        part(public_key, "ecdsa-p384-sha384")
    );
    let restored =
        PqdsaKeyPair::from_pkcs8(&ML_DSA_65_SIGNING, &halves[1]).expect("the opened half");
    assert_eq!(
        restored.public_key().as_ref(),
        part(public_key, "ml-dsa-65")
    );

    let attempts = identity::get_by_id(&desk.handle, signer.actor())
        .await?
        .failed_attempts;
    let signed = signing::sign(&signer, as_reviewed(&desk.report, Some(PASSWORD), None)).await?;
    assert_eq!(signed.meaning, "reviewed");
    assert_eq!(signed.signer_name, "Somebody");
    assert_eq!(signed.kind, "ordinary");
    assert_eq!(
        identity::get_by_id(&desk.handle, signer.actor())
            .await?
            .failed_attempts,
        attempts,
        "signing does not count against the account"
    );

    let bytes = signing::document(&desk.handle, "report", &desk.report).await?;
    let answered = FAKE.lines(&desk.handle, &desk.report).await?;
    assert_eq!(bytes, answered, "the signed bytes are the source's");
    assert_eq!(signed.digest, signing::digest(&bytes));
    let mut flipped = bytes.clone();
    flipped[0] ^= 0xff;
    assert_ne!(signing::digest(&bytes), signing::digest(&flipped));

    let checked = signing::verify(&signer, &signed.id).await?;
    assert!(checked.found);
    assert_eq!(checked.signer_name, "Somebody");
    assert_eq!(checked.meaning, "reviewed");
    assert_eq!(checked.document_kind, "report");
    let shown = serde_json::to_string(&checked).expect("json");
    assert!(
        !shown.contains("example.com"),
        "no address on a verification"
    );
    assert!(!shown.contains(signer.actor()), "no account id");

    // A check with no server: the published halves over the published text,
    // which names the document's digest.
    let statement = checked.statement.as_deref().expect("what was signed");
    let said: serde_json::Value = serde_json::from_str(statement).expect("json");
    assert_eq!(said["digest"], signing::digest(&bytes));
    assert_eq!(said["digestAlgorithm"], "sha256");
    assert_eq!(said["algorithm"], "ecdsa-p384-sha384+ml-dsa-65");
    assert_eq!(said["key"], made.id);
    assert_eq!(said["kind"], "ordinary");
    let scoped = |id: &str| signing::digest(format!("{}\n{id}", signed.id).as_bytes());
    assert_eq!(said["signerAccountIdSha256"], scoped(signer.actor()));
    assert_eq!(said["companyIdSha256"], scoped("the"));
    assert!(!shown.contains("\"the\""));
    assert!(!shown.contains(&signed.chain));
    // The field order, spelling and time precision are part of the format.
    // A reader built later must reconstruct these exact bytes.
    assert_eq!(
        statement,
        format!(
            concat!(
                r#"{{"format":"xlarge-signature/2","id":"{}","kind":"ordinary","key":"{}","#,
                r#""algorithm":"ecdsa-p384-sha384+ml-dsa-65","digestAlgorithm":"sha256","#,
                r#""digest":"{}","documentKind":"report","documentId":"well-water","#,
                r#""companyIdSha256":"{}","companyName":"Water Works","#,
                r#""signerAccountIdSha256":"{}","signerName":"Somebody","#,
                r#""meaning":"reviewed","at":"{}"}}"#,
            ),
            signed.id,
            made.id,
            signing::digest(&bytes),
            scoped("the"),
            scoped(signer.actor()),
            signed.at.format("%Y-%m-%dT%H:%M:%S%.9fZ"),
        )
    );
    assert_eq!(made.id, signing::digest(checked.public_key.as_bytes()));
    let flipped_statement = statement.replacen("reviewed", "approved", 1);
    let halves: [(&str, &dyn aws_lc_rs::signature::VerificationAlgorithm); 2] = [
        ("ecdsa-p384-sha384", &ECDSA_P384_SHA384_FIXED),
        ("ml-dsa-65", &ML_DSA_65),
    ];
    for (name, algorithm) in halves {
        let sig = part(&checked.signature, name);
        let public = part(&checked.public_key, name);
        let checks = |text: &str| {
            aws_lc_rs::signature::VerificationAlgorithm::verify_sig(
                algorithm,
                &public,
                text.as_bytes(),
                &sig,
            )
        };
        assert!(checks(statement).is_ok(), "the public key checks it");
        assert!(
            checks(&flipped_statement).is_err(),
            "a changed byte does not"
        );
    }
    signing::check(&signer, &signed.id, &bytes).await?;
    let other = signing::check(&signer, &signed.id, &flipped)
        .await
        .expect_err("another document");
    assert_eq!(other.code, "esign.does_not_hold");

    assert!(audit::verify(&desk.handle).await?.is_whole());
    let mut chain = desk
        .handle
        .conn()
        .query("SELECT VALUE hash FROM audit WHERE action = 'esign.sign'")
        .await
        .map_err(AppError::from)?;
    let hashes: Vec<String> = chain.take(0).map_err(AppError::from)?;
    assert!(
        hashes.contains(&signed.chain),
        "the chain entry is the signature's"
    );

    let missing = signing::verify(&signer, "01NOTASIGNATURE")
        .await
        .expect_err("none");
    assert_eq!(missing.code, "esign.no_such_signature");
    assert_eq!(missing.status, 404);

    let id = &signed.id;
    kept_refused(
        &desk.handle,
        &format!("UPDATE type::record('signature', '{id}') SET meaning = 'approved'"),
    )
    .await?;
    kept_refused(
        &desk.handle,
        &format!("DELETE type::record('signature', '{id}')"),
    )
    .await?;
    kept_refused(
        &desk.handle,
        "UPDATE signing_key SET public_key = 'changed-and-still-the-wrong-length-but-legal-aaaa'",
    )
    .await?;
    kept_refused(&desk.handle, "DELETE signing_key").await?;
    kept_refused(&desk.handle, "DELETE signing_key_in_use").await?;
    Ok(())
}

/// A report the source does not have is no document, and writes nothing. A
/// source that fails otherwise says so in its own words.
#[tokio::test]
async fn a_report_the_source_does_not_have_is_not_signed() -> Result<()> {
    let desk = ready().await?;
    let signer = signed_in(&desk.db, "analyst@example.com").await?;
    signing::generate(&signer).await?;

    let missing = signing::sign(&signer, as_reviewed("no-such-report", Some(PASSWORD), None))
        .await
        .expect_err("no report");
    assert_eq!(missing.code, "esign.no_such_document");
    assert_eq!(missing.status, 404);
    let down = signing::sign(&signer, as_reviewed(DOWN, Some(PASSWORD), None))
        .await
        .expect_err("the source is down");
    assert_eq!(down.code, "fake.down");

    let mut written = desk
        .handle
        .conn()
        .query("SELECT VALUE id FROM signature")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<serde_json::Value> = written.take(0).map_err(AppError::from)?;
    assert!(ids.is_empty(), "nothing is signed: {ids:?}");
    Ok(())
}

/// A frozen document is the wired source's, by kind: a certificate it keeps
/// is signed over its bytes, and a kind it keeps none of is no document.
/// esign reads no other module's table for either (contract rule 10, spec
/// 207 step 3.B).
#[tokio::test]
async fn a_frozen_document_comes_from_the_source_and_from_no_table() -> Result<()> {
    let desk = ready().await?;
    let signer = signed_in(&desk.db, "analyst@example.com").await?;
    signing::generate(&signer).await?;
    matrix::grant(&signer, grant_role("certificate", "approved", "manager")).await?;
    matrix::grant(&signer, grant_role("notebook", "approved", "manager")).await?;
    let approved = |kind: &str, id: &str| Sign {
        document_kind: kind.into(),
        document_id: id.into(),
        meaning: "approved".into(),
        password: Some(PASSWORD.into()),
        app_code: None,
    };

    let signed = signing::sign(&signer, approved("certificate", CERTIFICATE)).await?;
    assert_eq!(signed.document_kind, "certificate");
    assert_eq!(signed.digest, signing::digest(b"COA-1: pH 7.1, frozen"));

    let none = signing::sign(&signer, approved("notebook", "PAGE-1"))
        .await
        .expect_err("the source keeps no notebook page");
    assert_eq!(none.code, "esign.no_such_document");
    assert_eq!(none.status, 404);
    let review = signing::document(&desk.handle, "review", "R-1")
        .await
        .expect_err("a review has no loader");
    assert_eq!(review.code, "esign.no_such_document");
    Ok(())
}

/// Three wrong passwords lock signing for fifteen minutes, not the account.
#[tokio::test]
async fn three_wrong_passwords_lock_signing() -> Result<()> {
    let desk = ready().await?;
    let signer = signed_in(&desk.db, "analyst@example.com").await?;
    signing::generate(&signer).await?;
    let before = identity::get_by_id(&desk.handle, signer.actor())
        .await?
        .failed_attempts;
    for _ in 0..2 {
        let err = signing::sign(
            &signer,
            as_reviewed(&desk.report, Some("not the password"), None),
        )
        .await
        .expect_err("wrong");
        assert_eq!(err.code, "esign.wrong_again");
    }
    let third = signing::sign(
        &signer,
        as_reviewed(&desk.report, Some("not the password"), None),
    )
    .await
    .expect_err("the third");
    assert_eq!(third.code, "esign.locked");
    let still = signing::sign(&signer, as_reviewed(&desk.report, Some(PASSWORD), None))
        .await
        .expect_err("locked");
    assert_eq!(still.code, "esign.locked");
    assert_eq!(
        identity::get_by_id(&desk.handle, signer.actor())
            .await?
            .failed_attempts,
        before
    );

    desk.handle
        .conn()
        .query(
            "UPDATE type::record('signing_lock', $user)
             SET locked_until = time::now() - 1m",
        )
        .bind(("user", signer.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let signed = signing::sign(&signer, as_reviewed(&desk.report, Some(PASSWORD), None)).await?;
    assert_eq!(signed.meaning, "reviewed");
    Ok(())
}

/// The app's code signs, and the sign-in's step is not spent.
#[tokio::test]
async fn a_second_factor_signs_without_the_password() -> Result<()> {
    let desk = ready().await?;
    let signer = signed_in(&desk.db, "analyst@example.com").await?;
    signing::generate(&signer).await?;
    let secret = b"12345678901234567890";
    let sealed = totp_key().seal(secret)?;
    desk.handle
        .guarded(
            "CREATE authenticator SET user = type::record('app_user', $user),
                 sealed = $sealed, key_id = $key, confirmed_at = time::now();",
        )
        .bind("user", signer.actor())
        .bind("sealed", &sealed)
        .bind("key", totp_key().id())
        .run()
        .await?;
    let code = format!(
        "{:06}",
        second_step::code_at(secret, second_step::step_of(signer.now()))
    );
    let signed = signing::sign(&signer, as_reviewed(&desk.report, None, Some(&code))).await?;
    assert_eq!(signed.signer_name, "Somebody");
    let mut left = desk
        .handle
        .conn()
        .query("SELECT last_step FROM authenticator WHERE user = type::record('app_user', $user)")
        .bind(("user", signer.actor().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = left.take(0).map_err(AppError::from)?;
    assert!(
        rows[0]["last_step"].is_null(),
        "signing does not spend the step"
    );
    Ok(())
}

/// A manager with the right signs a report as reviewed. An operator without
/// it is refused, and the refusal does not count toward the signing lock.
#[tokio::test]
async fn one_with_the_right_signs_and_one_without_is_refused() -> Result<()> {
    let desk = ready().await?;
    let manager = signed_in(&desk.db, "analyst@example.com").await?;
    signing::generate(&manager).await?;
    let signed = signing::sign(&manager, as_reviewed(&desk.report, Some(PASSWORD), None)).await?;
    assert_eq!(signed.meaning, "reviewed");
    assert_eq!(signed.document_kind, "report");

    let operator = person_as(
        &desk.db,
        &desk.handle,
        "operator@example.com",
        Role::Operator,
    )
    .await?;
    assert_eq!(matrix::mine(&manager).await?["report"]["reviewed"], true);
    assert_eq!(matrix::mine(&operator).await?["any"], false);
    let attempts = identity::get_by_id(&desk.handle, operator.actor())
        .await?
        .failed_attempts;
    let refused = signing::sign(
        &operator,
        as_reviewed(&desk.report, Some("not the password"), None),
    )
    .await
    .expect_err("no right");
    assert_eq!(refused.code, "esign.not_allowed");
    assert_eq!(refused.status, 403);
    assert_eq!(
        identity::get_by_id(&desk.handle, operator.actor())
            .await?
            .failed_attempts,
        attempts
    );
    let mut lock = desk
        .handle
        .conn()
        .query("SELECT failures FROM type::record('signing_lock', $user)")
        .bind(("user", operator.actor().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = lock.take(0).map_err(AppError::from)?;
    let failures = rows
        .first()
        .and_then(|row| row["failures"].as_i64())
        .unwrap_or(0);
    assert_eq!(failures, 0, "a missing right is not a wrong password");

    let again = matrix::grant(&manager, grant_role("report", "reviewed", "manager"))
        .await
        .expect_err("already granted");
    assert_eq!(again.code, "esign.right_exists");
    let both = matrix::grant(
        &manager,
        Grant {
            document_kind: "report".into(),
            meaning: "approved".into(),
            role: Some("operator".into()),
            user: Some(operator.actor().into()),
        },
    )
    .await
    .expect_err("one holder");
    assert_eq!(both.code, "esign.one_holder");

    let personal = matrix::grant(
        &manager,
        Grant {
            document_kind: "report".into(),
            meaning: "reviewed".into(),
            role: None,
            user: Some(operator.actor().into()),
        },
    )
    .await?;
    let signed = signing::sign(&operator, as_reviewed(&desk.report, Some(PASSWORD), None)).await?;
    assert_eq!(signed.signer_name, "Somebody");
    matrix::revoke(&manager, &personal.id).await?;
    let gone = signing::sign(&operator, as_reviewed(&desk.report, Some(PASSWORD), None))
        .await
        .expect_err("revoked");
    assert_eq!(gone.code, "esign.not_allowed");

    let broken = desk
        .handle
        .conn()
        .query(
            "CREATE signing_right SET document_kind = 'report', meaning = 'approved',
             holder = 'role:staff', role = NONE, person = NONE",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a right names one");
    assert_eq!(broken.code, "esign.one_holder");
    Ok(())
}

#[tokio::test]
async fn the_public_name_comes_from_the_signed_document() -> Result<()> {
    let desk = ready().await?;
    let signer = signed_in(&desk.db, "analyst@example.com").await?;
    signing::generate(&signer).await?;
    let signed = signing::sign(&signer, as_reviewed(&desk.report, Some(PASSWORD), None)).await?;
    let answer = serde_json::to_value(signing::verify(&signer, &signed.id).await?).unwrap();
    assert_eq!(answer["companyName"], "Water Works");
    assert!(answer.get("rows").is_none());
    Ok(())
}

/// The issuer's name is text in the document's own object, and no longer than
/// the signer's name beside it. Anything else is no name, and the signature
/// is written without one.
#[tokio::test]
async fn a_company_name_is_text_of_a_name_s_length() -> Result<()> {
    let desk = ready().await?;
    let signer = signed_in(&desk.db, "analyst@example.com").await?;
    signing::generate(&signer).await?;
    let long = format!(r#"{{"companyName":"{}"}}"#, "é".repeat(1_000_000));
    let cut = "é".repeat(200);
    for (document, name) in [
        (r#"["Customer Ltd"]"#, None),
        (r#"{"companyName":" Customer Ltd "}"#, Some("Customer Ltd")),
        (r#"[{"companyName":"Customer Ltd"}]"#, None),
        (r#"{"companyName":["Customer Ltd"]}"#, None),
        (r#"{"companyName":{"name":"Customer Ltd"}}"#, None),
        (r#"{"companyName":7}"#, None),
        (r#"{"companyName":"  "}"#, None),
        (long.as_str(), Some(cut.as_str())),
    ] {
        let input = as_reviewed(&desk.report, Some(PASSWORD), None);
        let signed = signing::sign_bytes(&signer, input, document.as_bytes()).await?;
        let answer = signing::verify(&signer, &signed.id).await?;
        let start: String = document.chars().take(60).collect();
        assert_eq!(answer.company_name.as_deref(), name, "{start}");
    }
    Ok(())
}
