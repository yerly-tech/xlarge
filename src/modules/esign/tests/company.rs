//! A signature is read in the company of the record it signed (spec 189). Two
//! companies, one person in each, one in both, the server, and somebody with
//! no session who checks a signature.

use serde_json::{Value, json};
use xlarge_module_esign::{actions, published, signing};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use crate::rules::{Desk, REPORT, as_reviewed, ready};

const PASSWORD: &str = "a long enough password";

/// Somebody of these companies and of no other, working in the first one named.
async fn member(db: &Db, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@acme.test", companies.join("-"));
    let user = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Manager,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(handle, company, &user.id).await?;
    }
    let grant = identity::sign_in(handle, &email, PASSWORD).await?;
    rows(
        handle,
        &format!(
            "UPDATE session SET current_company = type::record('company', '{}')
             WHERE user = type::record('app_user', '{}') RETURN NONE",
            companies[0], user.id
        ),
    )
    .await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    let mut response = handle.conn().query(sql).await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn done(handle: &Handle, sql: &str) -> Result<()> {
    handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

/// What an answer says, its refusal included, with what was asked about taken
/// out: two that read the same tell the asker the same.
async fn said(registry: &Registry, who: &Ctx, action: &str, input: &Value, about: &str) -> String {
    let words = match registry.call(who, action, input.clone()).await {
        Ok(answer) => answer.to_string(),
        Err(err) => format!(
            "{} {} {:?} {:?}",
            err.status, err.code, err.field, err.params
        ),
    };
    words.replace(about, "*")
}

struct Two {
    desk: Desk,
    registry: Registry,
    first: Ctx,
    south: Ctx,
    both: Ctx,
    server: Ctx,
}

/// The fake source's one report is south's: its record is a quality check.
async fn two() -> Result<Two> {
    let desk = ready().await?;
    done(
        &desk.handle,
        &format!(
            "CREATE company:south SET name = 'South';
             DEFINE TABLE quality_check SCHEMALESS;
             CREATE type::record('quality_check', '{REPORT}') SET company = company:south;
             CREATE quality_check:own SET company = company:the;"
        ),
    )
    .await?;
    xlarge_platform::entitlement::grant(&desk.db, "acme", "esign", None, None).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.say_write_companies(&actions::COMPANIES)?;
    let first = member(&desk.db, &desk.handle, &["the"]).await?;
    let south = member(&desk.db, &desk.handle, &["south"]).await?;
    let both = member(&desk.db, &desk.handle, &["the", "south"]).await?;
    let server = Ctx::system(&desk.db, &Store::in_memory(), "acme").await?;
    signing::generate(&first).await?;
    Ok(Two {
        desk,
        registry,
        first,
        south,
        both,
        server,
    })
}

impl Two {
    async fn sign(&self, who: &Ctx, document: &str) -> Result<String> {
        let input = as_reviewed(document, Some(PASSWORD), None);
        Ok(published::sign_bytes(who, input, b"the bytes").await?.id)
    }

    /// The documents whose signatures this person's list shows.
    async fn listed(&self, who: &Ctx) -> Result<Vec<String>> {
        let list = self.registry.call(who, "esign.list", json!({})).await?;
        let mut documents: Vec<String> = list["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["documentId"].as_str().expect("a document").to_string())
            .collect();
        documents.sort();
        Ok(documents)
    }
}

#[tokio::test]
async fn a_signature_is_read_in_its_record_s_company() -> Result<()> {
    let two = two().await?;
    // Somebody of both signs south's report, working in the first company.
    let ask = |document: &str| {
        json!({ "documentKind": "report", "documentId": document, "meaning": "reviewed",
                "password": PASSWORD })
    };
    let signed = two
        .registry
        .call(&two.both, "esign.sign", ask(REPORT))
        .await?;
    let theirs = signed["id"].as_str().expect("an id").to_string();
    let own = two.sign(&two.first, "own").await?;
    // A document that is no record here is kept where it was signed.
    let bare = two.sign(&two.south, "a-year-s-report").await?;
    let mut wrong = Vec::new();
    for id in [&theirs, &bare] {
        for action in ["esign.get", "esign.verify"] {
            let other = said(&two.registry, &two.first, action, &json!({ "id": id }), id).await;
            let nobodys = json!({ "id": "nobody" });
            let nobodys = said(&two.registry, &two.first, action, &nobodys, "nobody").await;
            if other != nobodys {
                wrong.push(format!("{action}: {other}, and not {nobodys}"));
            }
            for (who, name) in [
                (&two.south, "south"),
                (&two.both, "both"),
                (&two.server, "the server"),
            ] {
                let read = two.registry.call(who, action, json!({ "id": id })).await;
                if read.is_err() {
                    wrong.push(format!("{action}: {name} reads {read:?}"));
                }
            }
        }
    }
    let other = said(
        &two.registry,
        &two.first,
        "esign.sign",
        &ask(REPORT),
        REPORT,
    )
    .await;
    let nobodys = ask("nobody");
    let nobodys = said(&two.registry, &two.first, "esign.sign", &nobodys, "nobody").await;
    if other != nobodys {
        wrong.push(format!("esign.sign: {other}, and not {nobodys}"));
    }
    for (who, name, shown) in [
        (&two.first, "the first", vec!["own"]),
        (&two.south, "south", vec!["a-year-s-report", REPORT]),
        (&two.both, "both", vec!["a-year-s-report", "own", REPORT]),
    ] {
        let listed = two.listed(who).await?;
        if listed != shown {
            wrong.push(format!("{name}'s list shows {listed:?}"));
        }
    }
    let session = "SELECT VALUE record::id(id) FROM signature";
    let read = rows(&two.first.handle().company_read(), session).await?;
    if read != [own.as_str()] {
        wrong.push(format!("the first company's session reads {read:?}"));
    }
    // Whoever holds a signature's id checks it with no session.
    let stranger = Ctx::stranger(&two.desk.db, &Store::in_memory(), "acme").await?;
    let checked = two
        .registry
        .call(&stranger, "esign.verify", json!({ "id": theirs }))
        .await?;
    assert_eq!(checked["found"], true);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A workspace of the version before: its signatures have no company. The
/// upgrade gives each its record's, once, and changes nothing else of it.
#[tokio::test]
async fn a_signature_from_before_is_given_its_record_s_company() -> Result<()> {
    let two = two().await?;
    let handle = &two.desk.handle;
    for document in [REPORT, "own", "gone"] {
        two.sign(&two.first, document).await.ok();
    }
    // Neither names a company's record: each stays with who signed it.
    two.sign(&two.south, "year").await?;
    two.sign(&two.both, "year-of-both").await?;
    let all = "SELECT document_id, digest, sig, signer, at, chain FROM signature ORDER BY id";
    let was = rows(handle, all).await?;
    done(
        handle,
        "REMOVE FIELD company ON signature;
         DEFINE EVENT OVERWRITE signature_is_not_rewritten ON TABLE signature WHEN false THEN {};
         DEFINE TABLE OVERWRITE signature SCHEMALESS PERMISSIONS FOR select FULL;
         UPDATE signature SET company = NONE;
         DEFINE TABLE OVERWRITE signature SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE EVENT OVERWRITE signature_is_not_rewritten ON TABLE signature
             WHEN $event = 'UPDATE' THEN { THROW '{\"code\":\"esign.kept\"}' };
         UPDATE _schema_version:esign SET version = 3, fingerprint = NONE;",
    )
    .await?;
    xlarge_module_esign::migrate(handle).await?;
    let given = rows(
        handle,
        "SELECT VALUE string::concat(document_id, ' ', record::id(company))
         FROM signature ORDER BY document_id",
    )
    .await?;
    let report = format!("{REPORT} south");
    let wanted = [
        "gone the",
        "own the",
        report.as_str(),
        "year south",
        "year-of-both the",
    ];
    assert_eq!(given, wanted);
    assert_eq!(rows(handle, all).await?, was);
    for change in [
        "UPDATE signature SET company = company:the",
        "UPDATE signature SET signer_name = 'Else'",
    ] {
        let kept = done(handle, change).await.expect_err("a signature is kept");
        assert_eq!(kept.code, "esign.kept", "{change}");
    }
    Ok(())
}
