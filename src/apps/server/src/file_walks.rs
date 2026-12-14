//! The walks of files in and out, uploads and their names, loads from spreadsheets, a screen taken away as a file (they lived in `http.rs` until spec 087).
#![cfg(test)]

use crate::company_reads_walks::only_in;
use crate::walk_helpers::*;
use xlarge_platform::files::{self, NewAttachment, Retention};

/// An export walks every page, and stops at a ceiling. A file that stopped
/// there used to look exactly like one holding the whole register — same
/// columns, same footer, half the rows — and reconciling against it finds
/// the missing half only by accident.
#[tokio::test]
async fn a_file_that_holds_less_than_the_list_says_so_on_its_face() {
    let server = ready().await;
    let owner = server.owner().await;

    // More than one page, and more than this build's ceiling.
    for n in 0..=xlarge_platform::page::MAX_LIMIT {
        let (status, made) = server
            .post(
                serde_json::json!({
                    "surfaceId": "", "action": "departments.create",
                    "context": { "code": format!("D{n:04}"), "name": format!("Department {n}") }
                }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{made}");
    }

    let (status, text) = server
        .send(
            Request::builder()
                .uri("/api/v1/export/departments.list?shape=csv")
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    // A page of rows is already past this build's ceiling, so the file is
    // one page: a header, those rows, and the line that says there are more.
    let held = xlarge_platform::page::MAX_LIMIT as usize;
    assert!(held >= MOST_ROWS, "the ceiling is not reached in one page");
    assert_eq!(
        lines.len(),
        held + 2,
        "a header, one page of rows, and one line saying the list went on"
    );
    assert_eq!(
        lines.last().copied(),
        Some(format!("… {held}+").as_str()),
        "the file stopped short of the list and said nothing"
    );

    // A list that fits says nothing of the sort.
    let (status, text) = server
        .send(
            Request::builder()
                .uri("/api/v1/export/partners.list?shape=csv")
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    assert!(
        !text.contains('…'),
        "a whole list said it had been cut short: {text}"
    );
}

/// What kind of value a column holds is the screen's own declaration, and
/// it has to reach the file: a spreadsheet writes a number as a number so a
/// total adds up, and a printed page puts it to the right. It was dropped
/// on the way, so every quantity and every amount in this build left as
/// text.
#[test]
fn a_column_a_screen_calls_a_number_is_a_number_in_the_file() {
    let mut numbers = 0;
    for (surface, text) in modules::surfaces() {
        let def = SurfaceDef::parse(text).expect("a surface");
        let built = columns_of(&def, |code| code.to_string());
        let declared: Vec<(String, bool)> = def
            .components
            .iter()
            .filter(|component| component.component_type == "Table")
            .filter_map(|component| component.properties.get("columns"))
            .filter_map(|value| value.as_array())
            .flatten()
            .filter_map(|column| {
                let column = column.as_table()?;
                let field = column.get("field")?.as_str()?.to_string();
                let format = column
                    .get("format")
                    .and_then(|value| value.as_str())
                    .unwrap_or(xlarge_catalog::format::TEXT);
                Some((
                    field,
                    matches!(
                        format,
                        xlarge_catalog::format::NUMBER
                            | xlarge_catalog::format::DECIMAL
                            | xlarge_catalog::format::MONEY
                    ),
                ))
            })
            .collect();
        assert_eq!(declared.len(), built.len(), "{surface}");
        for ((field, is_a_number), column) in declared.iter().zip(built.iter()) {
            assert_eq!(&column.field, field, "{surface}");
            assert_eq!(
                column.numeric,
                *is_a_number,
                "{surface}: the column `{field}` is declared {}, and the file was told \
                 otherwise",
                if *is_a_number { "a number" } else { "text" }
            );
            if *is_a_number {
                numbers += 1;
            }
        }
    }
    assert!(
        numbers > 0,
        "no screen in this build declares a number, so this test proves nothing"
    );
}

#[tokio::test]
async fn a_file_too_large_to_take_is_refused_with_the_limit_in_words() {
    let server = ready().await;
    let token = server.owner().await;
    let too_much = vec![b'x'; MOST_BYTES + 1];
    let (status, answer) = server
        .send_json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("x-file-name", "huge.bin")
                .body(Body::from(too_much))
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 413, "{answer}");
    assert_eq!(answer["code"], "files.too_large");
    assert_eq!(answer["params"]["most"], "25");
}

#[tokio::test]
async fn a_file_goes_in_at_the_door_and_comes_back_through_the_registry() {
    let server = ready().await;
    let token = server.owner().await;

    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/pdf")
                .header("x-file-name", "report.pdf")
                .header("x-file-about", "partner:one")
                .body(Body::from("%PDF-1.7\nthe signed report"))
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let attached: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(attached["name"], "report.pdf");
    assert_eq!(attached["size"], 26);
    // xlarge's answer to what an upload is: the type its bytes say
    // (spec 021) and the record as it was sent (spec 012).
    assert_eq!(attached["contentType"], "application/pdf");
    assert_eq!(attached["about"], "partner:one");

    // It is in the chain, because it went through the registry like
    // everything else that changes anything.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    assert!(
        entries.iter().any(|entry| entry.action == "files.attach"),
        "a file arriving is a change somebody made"
    );

    // And it comes back byte for byte.
    let id = attached["id"].as_str().expect("an id");
    let (status, _) = server
        .get(&format!("/api/v1/files/{id}"), Some(&token))
        .await;
    assert_eq!(status, 200);
    // As the type it was stored with, which a browser is told not to
    // second-guess: a picture that is really a page is never run as one
    // (Yerly's audit, 2026-09-29).
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(
        response
            .headers()
            .get("x-content-type-options")
            .and_then(|value| value.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/pdf")
    );
    // Always a download, never shown in place (spec 021).
    assert!(
        response
            .headers()
            .get("content-disposition")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("attachment;")),
        "a file is handed over as a download"
    );

    // A page is not kept, whatever it is called or claims to be: it would
    // run on the product's own origin (the company, spec 021).
    let prefix = xlarge_platform::files::prefix_of(&server.tenant);
    let before = server.files.keys(&prefix).await.expect("keys").len();
    for (claimed, name, bytes) in [
        (
            "text/html",
            "page.html",
            &b"<!DOCTYPE html><script>alert(1)</script>"[..],
        ),
        (
            "image/png",
            "logo.png",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"/>",
        ),
        (
            "application/pdf",
            "report.pdf",
            b"<html><body>not a pdf</body></html>",
        ),
    ] {
        let (status, answer) = server
            .send_json(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/files")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", claimed)
                    .header("x-file-name", name)
                    .body(Body::from(bytes.to_vec()))
                    .expect("a request"),
            )
            .await;
        assert_eq!(status, 400, "{name}: {answer}");
        assert_eq!(answer["code"], "files.type_not_allowed", "{name}");
    }
    assert_eq!(
        server.files.keys(&prefix).await.expect("keys").len(),
        before,
        "nothing of a refused page was kept"
    );
    // Text is kept as text, and still handed over as a download: a note
    // that mentions a tag is never drawn as a page.
    let (status, note) = server
        .send_json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "text/html")
                .header("x-file-name", "note.html")
                .body(Body::from("Bring the samples by noon."))
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{note}");
    assert_eq!(note["contentType"], "text/plain");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/files/{}",
                    note["id"].as_str().expect("an id")
                ))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    assert_eq!(header("content-type").as_deref(), Some("text/plain"));
    assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"));
    assert!(header("content-disposition").is_some_and(|value| value.starts_with("attachment;")));

    // Anybody signed in who may read files reads it, and the list of
    // files is open: xlarge's answers to who reads a file (spec 012).
    let staff = server.joins(Role::Staff).await;
    let (status, body) = server
        .get(&format!("/api/v1/files/{id}"), Some(&staff))
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.list", "context": {} }),
            Some(&staff),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    // A stranger gets neither end of it.
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .body(Body::from("mine now"))
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 401);
    let (status, _) = server.get(&format!("/api/v1/files/{id}"), None).await;
    assert_eq!(status, 401);
}

/// Spec 028: a bank's statement loads from its spreadsheet. Two equal
/// lines of one day with no bank id and no balance are two real payments
/// and both stay; the same file a second time adds nothing.
#[tokio::test]
async fn a_bank_statement_loads_once_and_keeps_two_equal_payments() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, account) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "bank.add_account",
                "context": { "name": "Main", "bank": "Ziraat",
                    "iban": "TR33 0006 1005 1978 6457 8413 26", "ledgerAccount": "102" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{account}");
    let statement = "account,day,amount,description,counterparty\n\
                     Main,2026-09-30,100,EFT,Ali Veli\n\
                     Main,2026-09-30,100,EFT,Ali Veli\n";
    let job = loaded(&server, &owner, "statement.csv", "bank.add_line", statement).await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(2), Some(0)),
        "{job}"
    );

    let (status, file) = server
        .send_json(a_sheet(&owner, "statement.csv", statement))
        .await;
    assert_eq!(status, 200, "{file}");
    let (status, again) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.start",
                "context": { "file": file["id"], "action": "bank.add_line" } }),
            Some(&owner),
        )
        .await;
    assert_ne!(status, 200, "the same statement again: {again}");
    assert!(
        again.to_string().contains("imports.already_loaded"),
        "{again}"
    );
    let (_, summary) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "bank.summary", "context": {} }),
            Some(&owner),
        )
        .await;
    assert_eq!(summary["open"], 2, "{summary}");
}

/// Two companies, and somebody who belongs to each of them alone. The owner
/// belongs to both.
async fn two_companies(server: &Fixture) -> (Ctx, Ctx, Ctx) {
    let owner = server.owner().await;
    let (status, added) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "identity.add_company",
                "context": { "id": "north", "name": "Northern Holding" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{added}");
    let both = Ctx::open(&server.db, &server.files, "acme", &owner)
        .await
        .expect("the owner's session");
    assert_eq!(both.companies().len(), 2, "{:?}", both.companies());
    let the = only_in(server, "the").await;
    let north = only_in(server, "north").await;
    for (who, name, iban) in [
        (&the, "Main", "TR33 0006 1005 1978 6457 8413 26"),
        (&north, "Main", "DE89 3704 0044 0532 0130 00"),
    ] {
        call(
            who,
            "bank.add_account",
            serde_json::json!({ "name": name, "bank": "Ziraat", "iban": iban,
                "ledgerAccount": "102" }),
        )
        .await
        .expect("an account");
    }
    (the, north, both)
}

async fn call(
    who: &Ctx,
    action: &str,
    input: serde_json::Value,
) -> xlarge_platform::error::Result<serde_json::Value> {
    crate::modules::registry()
        .expect("the registry")
        .call(who, action, input)
        .await
}

/// Check these rows and load them: the job as it ends, or the refusal's code.
async fn load_rows(who: &Ctx, action: &str, rows: &str) -> Result<serde_json::Value, String> {
    let started = call(
        who,
        "imports.start",
        serde_json::json!({ "rows": rows, "action": action }),
    )
    .await
    .map_err(|why| why.code)?;
    call(
        who,
        "imports.commit",
        serde_json::json!({ "id": started["id"] }),
    )
    .await
    .map_err(|why| why.code)
}

/// A file uploaded by somebody in one company, kept as the scratch file an
/// import reads.
async fn attached(server: &Fixture, who: &Ctx, name: &str, text: &str) -> String {
    files::attach(
        who.handle(),
        &server.files,
        who.tenant(),
        &who.principal().user,
        NewAttachment {
            name,
            content_type: "text/csv",
            bytes: text.as_bytes().to_vec(),
            about: None,
            retention: Retention::Scratch,
        },
    )
    .await
    .expect("an uploaded file")
    .id
}

/// A statement line belongs to one company, so the same bytes loaded in one
/// company hold nothing back from another: each names its own "Main". A
/// partner is every company's, and the same file of them loads once.
#[tokio::test]
async fn the_same_file_loads_once_in_each_company_that_owns_its_rows() {
    let server = ready().await;
    let (the, north, _) = two_companies(&server).await;

    let statement = "account,day,amount,description\n\
                     Main,2026-09-30,100,EFT\n\
                     Main,2026-09-30,100,EFT\n";
    for who in [&the, &north] {
        let job = load_rows(who, "bank.add_line", statement)
            .await
            .unwrap_or_else(|code| panic!("{:?}: {code}", who.companies()));
        assert_eq!(job["done"], 2, "{job}");
    }
    for who in [&the, &north] {
        assert_eq!(
            load_rows(who, "bank.add_line", statement).await,
            Err("imports.already_loaded".into()),
            "{:?}: the same statement again",
            who.companies()
        );
        let summary = call(who, "bank.summary", serde_json::json!({}))
            .await
            .expect("a summary");
        assert_eq!(summary["open"], 2, "{summary}");
    }

    let partners = "code,name\nC-1,Deniz Su\n";
    let job = load_rows(&the, "partners.create", partners)
        .await
        .expect("partners");
    assert_eq!(job["done"], 1, "{job}");
    assert_eq!(
        load_rows(&north, "partners.create", partners).await,
        Err("imports.already_loaded".into()),
        "a partner is every company's"
    );
}

/// A line goes to the company of the account it names, not to the one its
/// loader is working in. Somebody in both companies could have put a file's
/// rows in either, so nobody loads that file after them, and they do not load
/// one that either company has loaded.
#[tokio::test]
async fn a_file_loaded_by_somebody_in_both_companies_is_not_loaded_again_in_either() {
    let server = ready().await;
    let (the, north, both) = two_companies(&server).await;

    let of_north = "account,day,amount,description\n\
                    DE89370400440532013000,2026-09-30,100,EFT\n";
    let job = load_rows(&both, "bank.add_line", of_north)
        .await
        .expect("a statement of the other company");
    assert_eq!(job["done"], 1, "{job}");
    assert_eq!(
        load_rows(&north, "bank.add_line", of_north).await,
        Err("imports.already_loaded".into())
    );

    let of_the = "account,day,amount,description\n\
                  TR330006100519786457841326,2026-09-30,100,EFT\n";
    let job = load_rows(&the, "bank.add_line", of_the)
        .await
        .expect("a statement");
    assert_eq!(job["done"], 1, "{job}");
    assert_eq!(
        load_rows(&both, "bank.add_line", of_the).await,
        Err("imports.already_loaded".into())
    );
    for who in [&the, &north] {
        let summary = call(who, "bank.summary", serde_json::json!({}))
            .await
            .expect("a summary");
        assert_eq!(summary["open"], 1, "{summary}");
    }
}

/// A load from before a claim named its company does not say where its rows
/// went, so it still holds its file in every company.
#[tokio::test]
async fn a_file_loaded_before_claims_named_a_company_stays_loaded_in_each() {
    let server = ready().await;
    let (the, north, _) = two_companies(&server).await;
    let statement = "account,day,amount,description\nMain,2026-09-30,100,EFT\n";
    load_rows(&the, "bank.add_line", statement)
        .await
        .expect("a statement");
    server
        .db
        .tenant_as_server(&server.tenant)
        .await
        .expect("the server's own handle")
        .conn()
        .query("UPDATE import_job SET claim = action + ':' + checksum")
        .await
        .and_then(|response| response.check())
        .expect("the claim as it was written then");
    for who in [&the, &north] {
        assert_eq!(
            load_rows(who, "bank.add_line", statement).await,
            Err("imports.already_loaded".into()),
            "{:?}",
            who.companies()
        );
    }
}

/// One person in north and one in both companies start the same bank
/// statement at the same moment. They write different claims, so only a
/// key both writes can meet on makes one job; repeated so the starts meet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_company_and_both_companies_starting_one_file_make_one_job() {
    let server = ready().await;
    let (_the, north, both) = two_companies(&server).await;
    let rounds = 20;
    for round in 0..rounds {
        let statement = format!(
            "account,day,amount,description\nDE89370400440532013000,2026-09-30,{},EFT-{round}\n",
            100 + round
        );
        let file = attached(&server, &north, "statement.csv", &statement).await;
        let (first, second) = tokio::join!(
            call(
                &north,
                "imports.start",
                serde_json::json!({ "file": &file, "action": "bank.add_line" })
            ),
            call(
                &both,
                "imports.start",
                serde_json::json!({ "file": &file, "action": "bank.add_line" })
            )
        );
        let made = [&first, &second]
            .iter()
            .filter(|answer| answer.is_ok())
            .count();
        assert_eq!(made, 1, "round {round}: {first:?} {second:?}");
        for answer in [first, second] {
            if let Err(why) = answer {
                assert_eq!(why.code, "imports.already_loaded", "round {round}: {why:?}");
            }
        }
    }
    let jobs: Vec<String> = server
        .db
        .tenant_as_server(&server.tenant)
        .await
        .expect("the server handle")
        .conn()
        .query("SELECT VALUE record::id(id) FROM import_job WHERE action = 'bank.add_line' ORDER BY id")
        .await
        .expect("the jobs")
        .take(0)
        .expect("the jobs");
    assert_eq!(jobs.len(), rounds, "{jobs:?}");
}

/// A person who belongs to no company of a workspace with several is refused
/// a company walled import as writing such a row is refused, and does not
/// hold the file back from north.
#[tokio::test]
async fn a_person_with_no_company_is_refused_and_north_still_loads() {
    let server = ready().await;
    let (_the, north, _both) = two_companies(&server).await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    identity::create_user(
        &handle,
        NewUser {
            email: "loner@example.com".into(),
            name: "Loner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("a person");
    let token = server
        .sign_in("loner@example.com", "a long enough password")
        .await;
    let nobody = Ctx::open(&server.db, &server.files, "acme", &token)
        .await
        .expect("a session");
    assert!(nobody.companies().is_empty(), "{:?}", nobody.companies());
    let statement = "account,day,amount,description\nDE89370400440532013000,2026-09-30,100,EFT\n";
    let file = attached(&server, &north, "statement.csv", statement).await;
    let refused = call(
        &nobody,
        "imports.start",
        serde_json::json!({ "file": &file, "action": "bank.add_line" }),
    )
    .await
    .expect_err("a person in no company");
    assert_eq!(refused.code, "identity.not_in_company");
    assert_eq!(refused.status, 403);
    let started = call(
        &north,
        "imports.start",
        serde_json::json!({ "file": &file, "action": "bank.add_line" }),
    )
    .await
    .expect("north starts the statement");
    let job = call(
        &north,
        "imports.commit",
        serde_json::json!({ "id": started["id"], "limit": 25 }),
    )
    .await
    .expect("north loads the statement");
    assert_eq!(job["done"], 1, "{job}");
}

/// Two people of two different single companies load the same statement
/// bytes at the same moment. Each company owns its rows, so both load:
/// meeting on the key holds neither back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_single_companies_load_the_same_file_at_once() {
    let server = ready().await;
    let (the, north, _both) = two_companies(&server).await;
    for round in 0..5 {
        let statement = format!(
            "account,day,amount,description\nMain,2026-09-30,{},EFT-{round}\n",
            100 + round
        );
        let (first, second) = tokio::join!(
            call(
                &the,
                "imports.start",
                serde_json::json!({ "rows": &statement, "action": "bank.add_line" })
            ),
            call(
                &north,
                "imports.start",
                serde_json::json!({ "rows": &statement, "action": "bank.add_line" })
            )
        );
        let first = first.unwrap_or_else(|why| panic!("the: round {round}: {why:?}"));
        let second = second.unwrap_or_else(|why| panic!("north: round {round}: {why:?}"));
        for (who, job) in [(&the, &first), (&north, &second)] {
            let done = call(
                who,
                "imports.commit",
                serde_json::json!({ "id": job["id"], "limit": 25 }),
            )
            .await
            .expect("a load");
            assert_eq!(done["done"], 1, "round {round}: {done}");
        }
    }
    let left: Vec<String> = server
        .db
        .tenant_as_server(&server.tenant)
        .await
        .expect("the server handle")
        .conn()
        .query("SELECT VALUE record::id(id) FROM import_claim")
        .await
        .expect("the keys")
        .take(0)
        .expect("the keys");
    assert!(left.is_empty(), "{left:?}");
}

// Spec 003: 1,000 partners, 1,000 products and 200 employees with
// positions load with a status per row, a uniqueness violation is reported
// by code and field, and the job resumes (the platform's own tests prove
// the resuming on a module made for it). Here at a tenth of the partners
// and products, in a debug build; `just rehearse how-heavy` loads the full
// size against a real database.
#[tokio::test]
async fn the_three_loads_of_phase_two_go_in_by_file_with_a_status_per_row() {
    let server = ready().await;
    let owner = server.owner().await;

    // Positions first, then the employees who hold them: one file cannot
    // refer to its own rows, so the order is the person's.
    let positions: String = std::iter::once("Kod,name,Yaka\n".to_string())
        .chain((1..=20).map(|i| {
            format!(
                "P-{i:02},Position {i},{}\n",
                if i % 2 == 0 { "Beyaz yaka" } else { "blue" }
            )
        }))
        .collect();
    let job = loaded(
        &server,
        &owner,
        "positions.csv",
        "employees.add_position",
        &positions,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(20), Some(0)),
        "{job}"
    );

    let employees: String = std::iter::once("name;phone;position;hired_at\n".to_string())
        .chain((1..=200).map(|i| {
            format!(
                "Employee {i};0532 000 {i:04};P-{:02};15.01.2026\n",
                i % 20 + 1
            )
        }))
        .collect();
    let job = loaded(
        &server,
        &owner,
        "employees.csv",
        "employees.create",
        &employees,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(200), Some(0)),
        "{job}"
    );

    // A business's own customer numbers come with them.
    // Each a real company tax number: nine digits and the check digit the
    // tax authority's rule gives them (spec 020).
    let vkn = |i: u32| {
        let first = format!("{i:09}");
        let mut sum = 0;
        for (at, digit) in first.chars().filter_map(|c| c.to_digit(10)).enumerate() {
            let shifted = (digit + 9 - at as u32) % 10;
            let mut weighted = (shifted * 2u32.pow(9 - at as u32)) % 9;
            if shifted != 0 && weighted == 0 {
                weighted = 9;
            }
            sum += weighted;
        }
        format!("{first}{}", (10 - sum % 10) % 10)
    };
    let partners: String = std::iter::once("code,name,kind,tax_number\n".to_string())
        .chain((1..=100).map(|i| format!("LAB-{i:04},Customer {i},customer,{}\n", vkn(i))))
        .collect();
    let job = loaded(
        &server,
        &owner,
        "partners.csv",
        "partners.create",
        &partners,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(100), Some(0)),
        "{job}"
    );

    let mut products: String = std::iter::once("sku,name,unit\n".to_string())
        .chain((1..=100).map(|i| format!("RG-{i:04},Reagent {i},KG\n")))
        .collect();
    products.push_str("RG-0007,Again,KG\nRG-9999,No unit,FURLONG\n");
    let job = loaded(
        &server,
        &owner,
        "products.csv",
        "products.create",
        &products,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(100), Some(2)),
        "{job}"
    );
    let (status, problems) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.problems",
                "context": { "job": job["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{problems}");
    let rows = problems["rows"].as_array().expect("rows");
    let said: Vec<(i64, &str, &str)> = rows
        .iter()
        .map(|r| {
            (
                r["n"].as_i64().unwrap_or_default(),
                r["code"].as_str().unwrap_or_default(),
                r["field"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        said,
        vec![
            (102, "products.sku_taken", "sku"),
            (103, "products.no_such_unit", "unit"),
        ],
        "{problems}"
    );

    // The employees were made by the person who loaded them, and no phone
    // is kept anywhere but on the employee cards. Every column the import
    // keeps is asked, including any added later — except the ones made of
    // digits by nature: a record id, a time and a checksum hold this
    // phone's first four sooner or later, and `…:13.250532Z` did.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut answer = handle
        .conn()
        .query(
            "SELECT * OMIT id, job, made, sent_at FROM import_row;
             SELECT * OMIT id, file, started_by, created_at, checksum FROM import_job",
        )
        .await
        .expect("a query");
    let rows: Vec<serde_json::Value> = answer.take(0).expect("the rows");
    let jobs: Vec<serde_json::Value> = answer.take(1).expect("the jobs");
    let kept: Vec<serde_json::Value> = rows.into_iter().chain(jobs).collect();
    assert!(
        !serde_json::to_string(&kept)
            .unwrap_or_default()
            .contains("0532"),
        "a phone was kept by the import: {}",
        kept.iter()
            .filter(|row| row.to_string().contains("0532"))
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
    let entries = xlarge_platform::audit::all(&handle)
        .await
        .expect("the chain");
    let imports = entries
        .iter()
        .filter(|e| e.action.starts_with("imports."))
        .map(|e| serde_json::to_string(&e.input).unwrap_or_default())
        .collect::<String>();
    // The cell as the sheet wrote it, and the same with its spaces taken
    // out: a record id in an entry's input is made of digits too, so the
    // needle has to be one a record id cannot grow by chance.
    for needle in ["0532 000", "05320000"] {
        assert!(
            !imports.contains(needle),
            "a phone reached an import's audit entry: {needle}"
        );
    }

    // Somebody who may not make an employee may not load them either.
    let operator = server.joins(Role::Operator).await;
    let (status, targets) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.targets", "context": {} }),
            Some(&operator),
        )
        .await;
    assert_eq!(status, 200, "{targets}");
    let offered: Vec<&str> = targets["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|t| t["action"].as_str())
        .collect();
    assert!(
        !offered.iter().any(|a| a.starts_with("employees.")),
        "{offered:?}"
    );
    assert!(offered.contains(&"partners.create"), "{offered:?}");
}

#[tokio::test]
async fn an_upload_that_is_refused_leaves_no_bytes_behind() {
    let server = ready().await;
    let prefix = xlarge_platform::files::prefix_of(&server.tenant);

    // Refused before a byte is kept: somebody who may only look.
    let staff = server.joins(Role::Staff).await;
    let (status, answer) = server
        .send_json(an_upload(&staff, "report.pdf", None))
        .await;
    assert_eq!(status, 403, "{answer}");
    assert_eq!(answer["code"], "action.not_allowed");
    assert!(
        server.files.keys(&prefix).await.expect("keys").is_empty(),
        "nothing was kept"
    );

    // Refused after the bytes arrived: a retention the product does not know.
    let owner = server.owner().await;
    let (status, answer) = server
        .send_json(an_upload(
            &owner,
            "report.pdf",
            Some(("x-file-retention", "forever-and-a-day")),
        ))
        .await;
    assert_eq!(status, 400, "{answer}");
    assert!(
        server.files.keys(&prefix).await.expect("keys").is_empty(),
        "the bytes that came in for it went back out"
    );

    // And one that is taken keeps exactly one copy.
    let (status, answer) = server
        .send_json(an_upload(&owner, "report.pdf", None))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(server.files.keys(&prefix).await.expect("keys").len(), 1);
}

/// An ordinary attachment is the uploader's: another operator cannot delete
/// it just because they hold `files.write`. A manager or the owner still can.
#[tokio::test]
async fn an_operator_cannot_remove_another_persons_file() {
    let server = ready().await;
    let first = server.joins_as("first@example.com", Role::Operator).await;
    let second = server.joins_as("second@example.com", Role::Operator).await;
    let manager = server.joins_as("manager@example.com", Role::Manager).await;
    let (status, attached) = server
        .send_json(an_upload(&first, "receipt.pdf", None))
        .await;
    assert_eq!(status, 200, "{attached}");
    let id = attached["id"].as_str().expect("an id").to_string();

    let (status, refused) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.remove",
                                "context": { "id": id } }),
            Some(&second),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "files.not_the_uploader", "{refused}");
    let (status, row) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.get",
                                "context": { "id": id } }),
            Some(&second),
        )
        .await;
    assert_eq!(status, 200, "the file is still there: {row}");

    let (status, removed) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.remove",
                                "context": { "id": id } }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 200, "{removed}");
    assert_eq!(removed["removed"], true, "{removed}");
}

#[tokio::test]
async fn a_file_keeps_a_turkish_name_there_and_back() {
    let server = ready().await;
    let owner = server.owner().await;
    // What a browser sends for "rapor-\u{e7}\u{131}kt\u{131}.pdf", written as escapes
    // here because source is English: a header cannot carry it raw.
    let (status, attached) = server
        .send_json(an_upload(&owner, "rapor-%C3%A7%C4%B1kt%C4%B1.pdf", None))
        .await;
    assert_eq!(status, 200, "{attached}");
    assert_eq!(attached["name"], "rapor-\u{e7}\u{131}kt\u{131}.pdf");

    let id = attached["id"].as_str().expect("an id");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let named = response
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .expect("a name that is plain text")
        .to_string();
    assert!(
        named.contains("filename*=UTF-8''rapor-%C3%A7%C4%B1kt%C4%B1.pdf"),
        "{named}"
    );
    assert!(named.contains("filename=\"rapor-__kt_.pdf\""), "{named}");
}

#[tokio::test]
async fn a_file_name_cannot_write_a_header_of_its_own() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, attached) = server
        .send_json(an_upload(
            &owner,
            "a.pdf%0D%0ASet-Cookie:%20session=theirs",
            None,
        ))
        .await;
    assert_eq!(status, 200, "{attached}");

    let id = attached["id"].as_str().expect("an id");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200, "the file still downloads");
    assert!(response.headers().get("set-cookie").is_none());
    let named = response.headers()["content-disposition"]
        .to_str()
        .expect("text");
    assert!(!named.contains('\r') && !named.contains('\n'), "{named}");
}

#[tokio::test]
async fn one_file_is_asked_for_by_its_id() {
    let server = ready().await;
    let owner = server.owner().await;
    let (_, attached) = server
        .send_json(an_upload(&owner, "report.pdf", None))
        .await;
    let id = attached["id"].as_str().expect("an id");

    let (status, row) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.get", "context": { "id": id } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{row}");
    assert_eq!(row["name"], "report.pdf");

    let (status, answer) = server
        .get("/api/v1/files/01M2KZZZZZZZZZZZZZZZZZZZZZ", Some(&owner))
        .await;
    assert_eq!(status, 404, "{answer}");
    assert_eq!(answer["code"], "files.not_found");
}

#[tokio::test]
async fn a_file_key_belonging_to_another_tenant_is_refused() {
    let server = ready().await;
    let token = server.owner().await;

    // The action is what records a file, and it checks that the key is in
    // this tenant's own space rather than trusting whoever called it.
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "files.attach",
                "context": {
                    "key": "tenants/globex/a-file-of-theirs",
                    "name": "theirs.pdf"
                }
            }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "files.not_yours");
}

#[tokio::test]
async fn a_kept_files_own_key_is_refused_and_the_file_stays() {
    let server = ready().await;
    let token = server.owner().await;
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/pdf")
                .header("x-file-name", "report.pdf")
                .body(Body::from("%PDF-1.7\nthe signed report"))
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let kept: serde_json::Value = serde_json::from_slice(&bytes).expect("json");

    // Its own key, in this workspace's space, named to the action that
    // sweeps up the key it is handed (Yerly's audit, 2026-10-05), with the
    // type its bytes say, so that the door's rule lets it through.
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "files.attach",
                "context": { "key": kept["key"], "name": "again.pdf",
                    "contentType": "application/pdf" }
            }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["code"], "files.already_attached");

    // And the file is still there, byte for byte.
    let id = kept["id"].as_str().expect("an id");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    assert_eq!(&bytes[..], b"%PDF-1.7\nthe signed report");
}

#[tokio::test]
async fn a_screen_can_be_taken_away_as_a_file_in_three_shapes() {
    let server = ready().await;
    let token = server.owner().await;

    for name in ["Globex", "Acme, Kimya"] {
        let (status, _) = server
            .post(
                serde_json::json!({
                    "surfaceId": "",
                    "action": "partners.create",
                    "context": { "name": name }
                }),
                Some(&token),
            )
            .await;
        assert_eq!(status, 200);
    }

    // A comma-separated file, with the screen's own columns and the labels
    // in the language that was asked for.
    let response = server
        .send(
            Request::builder()
                .uri("/api/v1/export/partners.list?shape=csv&language=tr")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(response.0, 200);
    let text = response.1;
    assert!(text.starts_with("Kod,Unvan"), "{text}");
    assert!(text.contains("\"Acme, Kimya\""), "{text}");
    assert!(text.contains("Globex"), "{text}");

    // A spreadsheet and a printed page, from the same table.
    for (shape, magic) in [("xlsx", "PK"), ("pdf", "%PDF-")] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/export/partners.list?shape={shape}"))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("a response");
        assert_eq!(response.status().as_u16(), 200, "{shape}");
        let disposition = response
            .headers()
            .get("content-disposition")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(
            disposition.contains(&format!("partners-list.{shape}")),
            "{disposition}"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .expect("a body");
        assert!(
            bytes.starts_with(magic.as_bytes()),
            "{shape}: not really a {shape}"
        );
    }
}

#[tokio::test]
async fn taking_a_screen_away_needs_the_same_permission_as_looking_at_it() {
    let server = ready().await;
    let staff = server.joins(Role::Staff).await;

    // Staff may read partners, so they may take the list away.
    let (status, _) = server
        .get("/api/v1/export/partners.list?shape=csv", Some(&staff))
        .await;
    assert_eq!(status, 200);

    // They may not read who is here, so they may not take that away either.
    let (status, _) = server
        .get("/api/v1/export/identity.people?shape=csv", Some(&staff))
        .await;
    assert_eq!(status, 403);

    // And a stranger takes nothing at all.
    let (status, _) = server.get("/api/v1/export/partners.list", None).await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn a_screen_with_nothing_to_read_cannot_be_taken_away() {
    let server = ready().await;
    let token = server.owner().await;
    let (status, body) = server
        .get("/api/v1/export/auth.sign-in?shape=csv", Some(&token))
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "report.nothing_to_export");
}

async fn taken(server: &Fixture, request: Request<Body>) -> (u16, axum::http::HeaderMap, Vec<u8>) {
    let response = server
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body")
        .to_vec();
    (status, headers, bytes)
}

fn header<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

/// An MP4 plays with one byte range and a PDF opens in place. HTML that
/// claims to be a video is refused and not stored. The ordinary route still
/// hands a file over as a download (spec 168).
#[tokio::test]
async fn a_video_lesson_plays_in_place_and_html_is_still_refused() {
    let server = ready().await;
    let token = server.owner().await;
    let prefix = xlarge_platform::files::prefix_of(&server.tenant);
    let mp4: &[u8] = b"\x00\x00\x00\x18ftypisom\x00\x00";

    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .method("POST")
            .uri("/api/v1/media")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "video/mp4")
            .header("x-file-name", "drill.mp4")
            .body(Body::from(mp4))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let attached: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(attached["contentType"], "video/mp4");
    let id = attached["id"].as_str().expect("an id");

    let (status, headers, bytes) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/media/{id}"))
            .header("authorization", format!("Bearer {token}"))
            .header("range", "bytes=4-7")
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 206, "{}", String::from_utf8_lossy(&bytes));
    assert_eq!(bytes, b"ftyp");
    assert_eq!(header(&headers, "content-type"), "video/mp4");
    assert_eq!(
        header(&headers, "content-range"),
        format!("bytes 4-7/{}", mp4.len())
    );
    assert!(header(&headers, "content-disposition").starts_with("inline;"));
    assert_eq!(header(&headers, "x-content-type-options"), "nosniff");
    assert_eq!(header(&headers, "accept-ranges"), "bytes");

    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .method("POST")
            .uri("/api/v1/files")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/pdf")
            .header("x-file-name", "notes.pdf")
            .body(Body::from("%PDF-1.7\nnotes"))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let pdf: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    let pdf_id = pdf["id"].as_str().expect("an id");
    let (status, headers, bytes) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/media/{pdf_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(&bytes[..], b"%PDF-1.7\nnotes");
    assert_eq!(header(&headers, "content-type"), "application/pdf");
    assert!(header(&headers, "content-disposition").starts_with("inline;"));
    assert_eq!(header(&headers, "x-content-type-options"), "nosniff");
    let (status, headers, _) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/files/{pdf_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(header(&headers, "content-disposition").starts_with("attachment;"));

    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .method("POST")
            .uri("/api/v1/files")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "text/plain")
            .header("x-file-name", "note.txt")
            .body(Body::from("just words"))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let note: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    let note_id = note["id"].as_str().expect("an id");
    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/media/{note_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 404);
    let refused: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(refused["code"], "files.not_played");
    let (status, headers, _) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/files/{note_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(header(&headers, "content-disposition").starts_with("attachment;"));

    let before = server.files.keys(&prefix).await.expect("keys").len();
    for (name, claimed, body) in [
        (
            "page.mp4",
            "video/mp4",
            &b"<!DOCTYPE html><script>alert(1)</script>"[..],
        ),
        ("notes.mp4", "video/mp4", b"%PDF-1.7\nnot a video"),
    ] {
        let (status, _, bytes) = taken(
            &server,
            Request::builder()
                .method("POST")
                .uri("/api/v1/media")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", claimed)
                .header("x-file-name", name)
                .body(Body::from(body))
                .expect("a request"),
        )
        .await;
        assert_eq!(status, 400, "{name}: {}", String::from_utf8_lossy(&bytes));
        let refused: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(refused["code"], "files.type_not_allowed", "{name}");
    }
    let after = server.files.keys(&prefix).await.expect("keys").len();
    assert_eq!(before, after, "a refused video left its bytes behind");
}

/// A printed page says whose it is before anything else, and still prints
/// when the workspace's name cannot be read (spec 010).
#[test]
fn a_printed_page_names_the_workspace_it_came_from() {
    assert_eq!(
        footer(
            Some("Acme Lab"),
            "Test report",
            "a@example.com",
            "2026-09-29 02:00"
        ),
        "Acme Lab \u{b7} Test report \u{b7} a@example.com \u{b7} 2026-09-29 02:00"
    );
    assert_eq!(
        footer(None, "Test report", "a@example.com", "2026-09-29 02:00"),
        "Test report \u{b7} a@example.com \u{b7} 2026-09-29 02:00"
    );
    assert_eq!(
        footer(Some("  "), "T", "a", "w"),
        "T \u{b7} a \u{b7} w",
        "a blank name is no name"
    );
}
