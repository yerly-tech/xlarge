//! The portal uses the laboratory's current answer, even on a second download.
use crate::walk_helpers::*;
use serde_json::{Value, json};
use xlarge_platform::{audit, company, entitlement, files, lookup};

const DOWNLOAD: &str = "/api/v1/export/customer_portal.report?shape=pdf&about=";

async fn portal() -> (Fixture, String, String, Value) {
    let server = ready().await;
    for module in ["lab_samples", "lab_reports"] {
        entitlement::grant(&server.db, "acme", module, None, None)
            .await
            .unwrap();
    }
    lookup::answer("lab_samples.partner_of", |handle, question| {
        Box::pin(async move {
            let (open, companies) = company::bound(handle);
            let partner: Vec<String> = handle
                .conn()
                .query(
                    "SELECT VALUE partner FROM type::record('test_sample', $id)
                     WHERE $open OR company IN $companies",
                )
                .bind(("id", lookup::field(&question, "id")?.to_owned()))
                .bind(("open", open))
                .bind(("companies", companies))
                .await?
                .take(0)?;
            Ok(json!(partner.first()))
        })
    });
    lookup::answer("lab_reports.report", |handle, question| {
        Box::pin(async move {
            let rows: Vec<Value> = handle
                .conn()
                .query("SELECT VALUE report FROM type::record('test_sample', $id)")
                .bind(("id", lookup::field(&question, "sample")?.to_owned()))
                .await?
                .take(0)?;
            Ok(json!({"rows":rows}))
        })
    });
    let owner = server.owner().await;
    let (status, partner) = server
        .post(
            json!({"surfaceId":"","action":"partners.create",
                   "context":{"name":"Water Works"}}),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{partner}");
    let handle = server.db.tenant(&server.tenant).await.unwrap();
    handle
        .conn()
        .query(
            "CREATE test_sample:ours SET partner = $partner, company = 'the';
             CREATE test_sample:theirs SET partner = 'another', company = 'the';
             CREATE test_sample:elsewhere SET partner = $partner, company = 'other'",
        )
        .bind(("partner", partner["id"].clone()))
        .await
        .unwrap()
        .check()
        .unwrap();
    let (status, issued) = server
        .post(
            json!({"surfaceId":"","action":"customer_portal.issue",
                   "context":{"partner":partner["id"]}}),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{issued}");
    let (status, opened) = server
        .post(
            json!({"surfaceId":"","action":"customer_portal.open",
                   "context":{"link":issued["secretLink"]}}),
            None,
        )
        .await;
    assert_eq!(status, 200, "{opened}");
    (
        server,
        owner,
        opened["token"].as_str().unwrap().to_owned(),
        partner["id"].clone(),
    )
}

async fn answer(server: &Fixture, row: Value) {
    server
        .db
        .tenant(&server.tenant)
        .await
        .unwrap()
        .conn()
        .query("UPDATE test_sample SET report = $row")
        .bind(("row", row))
        .await
        .unwrap()
        .check()
        .unwrap();
}

async fn page(server: &Fixture, token: &str) -> Value {
    let (status, page) = server
        .post(
            json!({"surfaceId":"","action":"screen:customer_portal.report",
                   "context":{"id":"ours"}}),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{page}");
    page
}

#[tokio::test]
async fn download_follows_the_revision_and_records_the_file() {
    let (server, owner, token, _) = portal().await;
    let handle = server.db.tenant(&server.tenant).await.unwrap();
    for revision in [1, 2] {
        let document = format!("%PDF-1.7\nsigned revision {revision}");
        let mut upload = an_upload(&owner, "unrelated.pdf", None);
        *upload.body_mut() = Body::from(document.clone());
        let (status, file) = server.send_json(upload).await;
        assert_eq!(status, 200, "{file}");
        let id = file["id"].as_str().unwrap();
        answer(
            &server,
            json!({"state":"issued","reportNo":"R/42","revision":revision,"file":id}),
        )
        .await;
        if revision == 1 {
            let screen = page(&server, &token).await;
            assert_eq!(
                screen[2]["updateDataModel"]["value"]["lines"][0]["reportNo"],
                "R/42"
            );
            for field in ["parameter", "value", "unit", "verdict"] {
                assert!(
                    !screen
                        .to_string()
                        .contains(&format!("customer_portal.field.{field}"))
                );
            }
        }
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("{DOWNLOAD}ours"))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let name = response.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .to_owned();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), document.as_bytes());
        assert!(name.contains(&format!("R-42-r{revision}.pdf")), "{name}");
        assert!(
            audit::all(&handle)
                .await
                .unwrap()
                .iter()
                .any(|entry| entry.kind == "portal"
                    && entry.action == "files.get"
                    && entry.input.as_ref().is_some_and(|v| v["id"] == id))
        );
        let row = files::get(&handle, id).await.unwrap();
        server.files.delete(&row.key).await.unwrap();
        let (status, error) = server.get(&format!("{DOWNLOAD}ours"), Some(&token)).await;
        assert_eq!(status, 404, "{error}");
        assert_eq!(error["code"], "files.not_found");
        assert!(error.to_string().contains(id), "{error}");
    }
}

#[tokio::test]
async fn download_is_bound_to_the_customer_company_and_live_session() {
    let (server, owner, token, partner) = portal().await;
    let (status, file) = server
        .send_json(an_upload(&owner, "private.pdf", None))
        .await;
    assert_eq!(status, 200, "{file}");
    let id = file["id"].as_str().unwrap();
    answer(
        &server,
        json!({"state":"issued","reportNo":"R","revision":1,"file":id}),
    )
    .await;
    for sample in ["theirs", "elsewhere", id] {
        let (status, error) = server
            .get(&format!("{DOWNLOAD}{sample}"), Some(&token))
            .await;
        assert_eq!(status, 404, "{error}");
        assert_eq!(error["code"], "customer_portal.no_such_sample");
    }
    assert_eq!(
        server
            .get(&format!("/api/v1/files/{id}"), Some(&token))
            .await
            .0,
        403
    );
    for selector in ["file", "issuedFile", "path"] {
        let (status, _) = server
            .get(&format!("{DOWNLOAD}ours&{selector}={id}"), Some(&token))
            .await;
        assert_eq!(status, 400, "{selector}");
    }
    let (status, revoked) = server
        .post(
            json!({"surfaceId":"","action":"customer_portal.withdraw",
                   "context":{"partner":partner}}),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{revoked}");
    assert_eq!(
        server.get(&format!("{DOWNLOAD}ours"), Some(&token)).await.0,
        401
    );
}

#[tokio::test]
async fn waiting_for_issue_and_a_legacy_report() {
    let (server, _, token, _) = portal().await;
    answer(&server, json!({"state":"no_report_yet"})).await;
    let screen = page(&server, &token).await;
    let components = screen[1]["updateComponents"]["components"]
        .as_array()
        .unwrap();
    let component = |id: &str| components.iter().find(|c| c["id"] == id).unwrap();
    let model = &screen[2]["updateDataModel"]["value"];
    let waiting = component("waiting");
    assert_eq!(waiting["code"], "customer_portal.no_report_yet");
    let path = waiting["when"]["@path"].as_str().unwrap();
    assert_eq!(model.pointer(path), Some(&json!(true)));
    for id in ["table", "download"] {
        let hidden = component(id)["unless"]["@path"].as_str().unwrap();
        assert_eq!(model.pointer(hidden), Some(&json!(true)));
    }
    let (status, error) = server.get(&format!("{DOWNLOAD}ours"), Some(&token)).await;
    assert!(status >= 400, "{error}");
    assert_eq!(error["code"], "customer_portal.no_report_yet");
    for legacy in [
        json!({"parameter":"pH","value":"7","unit":"1","verdict":"in_spec"}),
        json!({"state":null,"file":null,
               "parameter":"pH","value":"7","unit":"1","verdict":"in_spec"}),
    ] {
        answer(&server, legacy).await;
        assert!(
            page(&server, &token)
                .await
                .to_string()
                .contains("customer_portal.field.parameter")
        );
        assert!(
            server
                .bytes(&format!("{DOWNLOAD}ours"), &token)
                .await
                .starts_with(b"%PDF")
        );
    }
}

#[tokio::test]
async fn only_an_issued_report_leaves() {
    let (server, owner, token, _) = portal().await;
    let mut upload = an_upload(&owner, "draft.pdf", None);
    *upload.body_mut() = Body::from("%PDF-1.7\nnot issued");
    let (status, file) = server.send_json(upload).await;
    assert_eq!(status, 200, "{file}");
    for state in [
        json!("draft"),
        json!("withdrawn"),
        json!("Issued"),
        json!(null),
        json!(1),
    ] {
        answer(
            &server,
            json!({"state":state,"reportNo":"R","revision":1,"file":file["id"]}),
        )
        .await;
        let (status, error) = server.get(&format!("{DOWNLOAD}ours"), Some(&token)).await;
        assert_eq!(status, 500, "{state}: {error}");
        assert_eq!(error["code"], "lookup.bad_answer", "{state}");
    }
    // The same file is handed over once the laboratory says it was issued.
    answer(
        &server,
        json!({"state":"issued","reportNo":"R","revision":1,"file":file["id"]}),
    )
    .await;
    assert_eq!(
        server.bytes(&format!("{DOWNLOAD}ours"), &token).await,
        b"%PDF-1.7\nnot issued"
    );
}

#[tokio::test]
async fn an_expired_portal_session_cannot_download() {
    let (server, _, token, _) = portal().await;
    server
        .db
        .tenant(&server.tenant)
        .await
        .unwrap()
        .conn()
        .query("UPDATE session SET expires_at = time::now() - 1s WHERE kind = 'portal'")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(
        server.get(&format!("{DOWNLOAD}ours"), Some(&token)).await.0,
        401
    );
}

#[tokio::test]
async fn a_rejected_sample_has_no_report_to_wait_for_or_download() {
    let (server, _, token, _) = portal().await;
    answer(&server, json!({"state":"rejected"})).await;
    let screen = page(&server, &token).await;
    let components = screen[1]["updateComponents"]["components"]
        .as_array()
        .unwrap();
    let model = &screen[2]["updateDataModel"]["value"];
    for id in ["waiting", "rejected", "table", "download"] {
        let component = components.iter().find(|c| c["id"] == id).unwrap();
        let visible = if let Some(path) = component["when"]["@path"].as_str() {
            model.pointer(path) == Some(&json!(true))
        } else {
            let path = component["unless"]["@path"].as_str().unwrap();
            model.pointer(path) != Some(&json!(true))
        };
        assert_eq!(visible, id == "rejected", "{id}");
        if id == "rejected" {
            assert_eq!(component["code"], "customer_portal.rejected");
        }
    }
    let (status, error) = server.get(&format!("{DOWNLOAD}ours"), Some(&token)).await;
    assert!(status >= 400);
    assert_eq!(error["code"], "customer_portal.rejected");
}
