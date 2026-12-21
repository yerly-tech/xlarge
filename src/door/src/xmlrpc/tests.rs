use super::*;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::AppError;
use xlarge_platform::files::Store;
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};

use super::codec::{MOST_DEPTH, Value, decode_call, encode_ok, fault_of, to_json};
use super::plan::plan;
use super::service::{run, serve};

use crate::Limits;
use crate::http::Api;
use crate::workspaces::{Served, Turns};

fn echo(_ctx: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move { Ok(input) })
}

fn defined(name: &'static str, permission: &'static str, kind: ActionKind) -> ActionDef {
    ActionDef {
        name,
        permission,
        kind,
        confirm: false,
        script_safe: false,
        summary: "Echo the input, for the XML-RPC mapping.",
        personal: &[],
        handler: echo,
    }
}

async fn posted(app: &Router, path: &str, xml: &str) -> (StatusCode, String) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "text/xml")
                .body(Body::from(xml.to_string()))
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), MOST_BYTES)
        .await
        .expect("a body");
    (status, String::from_utf8(bytes.to_vec()).expect("utf-8"))
}

async fn door() -> Router {
    let api = Api {
        db: Db::in_memory().await.expect("a database"),
        files: Store::in_memory(),
        registry: Registry::new(),
        served: Served::One(TenantId::parse("acme").expect("a key")),
        turns: Turns::default(),
        limits: Limits::testing(),
        client_header: None,
    };
    serve(api)
}

#[test]
fn a_refusal_is_a_fault_with_the_door_s_code() {
    let xml = fault_of(&AppError::forbidden("product.not_allowed"));
    assert!(xml.contains("product.not_allowed"), "{xml}");
    assert!(xml.contains("<int>403</int>"), "{xml}");
}

#[test]
fn a_double_keeps_its_text_and_an_entity_is_decoded_once() {
    let body = r#"<?xml version="1.0"?>
        <methodCall>
          <methodName>execute_kw</methodName>
          <params>
            <param><value><double>10.50</double></value></param>
            <param><value><string>&#38;lt;</string></value></param>
            <param><value><base64>aGVsbG8=</base64></value></param>
            <param><value><nil/></value></param>
          </params>
        </methodCall>"#;
    let call = decode_call(body).expect("a call");
    assert_eq!(call.params[0], Value::Double("10.50".into()));
    assert_eq!(to_json(&call.params[0]), serde_json::json!("10.50"));
    assert_eq!(call.params[1], Value::Str("&lt;".into()));
    assert_eq!(call.params[2], Value::Bytes("aGVsbG8=".into()));
    assert_eq!(call.params[3], Value::Nil);
    let encoded = encode_ok(&call.params[0]);
    assert!(encoded.contains("<double>10.50</double>"), "{encoded}");
    assert!(!encoded.contains("10.5<"), "{encoded}");
    assert!(
        decode_call(
            r#"<methodCall><methodName>version</methodName><params>
        <param><value><double>nan</double></value></param></params></methodCall>"#
        )
        .is_err()
    );
}

#[test]
fn a_doctype_and_an_unknown_entity_are_refused() {
    let doctype = r#"<?xml version="1.0"?>
        <!DOCTYPE foo [<!ENTITY x "y">]>
        <methodCall><methodName>version</methodName></methodCall>"#;
    assert_eq!(
        decode_call(doctype).expect_err("a doctype").code,
        "xmlrpc.bad_body"
    );
    let named = r#"<?xml version="1.0"?>
        <methodCall><methodName>version</methodName>
        <params><param><value><string>&boom;</string></value></param></params>
        </methodCall>"#;
    assert_eq!(
        decode_call(named).expect_err("an entity").code,
        "xmlrpc.bad_body"
    );
}

#[test]
fn a_duplicate_member_and_a_deep_tree_are_refused() {
    let dup = r#"<?xml version="1.0"?><methodCall><methodName>version</methodName><params>
        <param><value><struct>
          <member><name>a</name><value><int>1</int></value></member>
          <member><name>a</name><value><int>2</int></value></member>
        </struct></value></param></params></methodCall>"#;
    assert_eq!(
        decode_call(dup).expect_err("a duplicate").code,
        "xmlrpc.bad_body"
    );
    let mut nested = String::new();
    for _ in 0..MOST_DEPTH + 2 {
        nested.push_str("<value><array><data>");
    }
    nested.push_str("<value><int>1</int></value>");
    for _ in 0..MOST_DEPTH + 2 {
        nested.push_str("</data></array></value>");
    }
    let body = format!(
        "<?xml version=\"1.0\"?><methodCall><methodName>version</methodName><params><param>{nested}</param></params></methodCall>"
    );
    assert_eq!(
        decode_call(&body).expect_err("too deep").code,
        "xmlrpc.bad_body"
    );
    let huge = format!("<methodCall>{}</methodCall>", " ".repeat(MOST_BYTES));
    assert_eq!(
        decode_call(&huge).expect_err("too big").code,
        "xmlrpc.too_large"
    );
}

#[test]
fn search_read_write_and_unlink_map_onto_the_registry() {
    let mut registry = Registry::new();
    registry
        .add([
            defined("shell.list", "shell.public", ActionKind::Read),
            defined("shell.get", "shell.public", ActionKind::Read),
            defined("shell.create", "shell.write", ActionKind::Write),
            defined("shell.update", "shell.write", ActionKind::Write),
            defined("shell.archive", "shell.write", ActionKind::Write),
            defined("shell.delete", "shell.write", ActionKind::Write),
        ])
        .expect("the actions");
    let domain = Value::Array(vec![Value::Array(vec![
        Value::Str("name".into()),
        Value::Str("ilike".into()),
        Value::Str("ada".into()),
    ])]);
    let kwargs = Value::Struct(vec![("limit".into(), Value::Int(10))]);
    let planned = plan(&registry, "shell", "search_read", &[domain], &kwargs).expect("a plan");
    assert_eq!(planned.calls[0].0, "shell.list");
    assert_eq!(planned.calls[0].1["query"], "ada");
    assert_eq!(planned.calls[0].1["limit"], 10);

    let ids = Value::Array(vec![Value::Str("one".into()), Value::Int(2)]);
    let vals = Value::Struct(vec![("name".into(), Value::Str("Ada".into()))]);
    let planned = plan(
        &registry,
        "shell",
        "write",
        &[ids.clone(), vals],
        &Value::Struct(vec![]),
    )
    .expect("a write");
    assert_eq!(planned.calls.len(), 2);
    assert!(planned.many_are_true);
    assert_eq!(planned.calls[0].0, "shell.update");
    assert_eq!(planned.calls[0].1["id"], "one");
    assert_eq!(planned.calls[1].1["id"], "2");
    assert_eq!(planned.calls[0].1["name"], "Ada");

    let planned =
        plan(&registry, "shell", "unlink", &[ids], &Value::Struct(vec![])).expect("an unlink");
    assert_eq!(planned.calls[0].0, "shell.archive");

    let mut only_delete = Registry::new();
    only_delete
        .add([defined("shell.delete", "shell.write", ActionKind::Write)])
        .expect("delete");
    let planned = plan(
        &only_delete,
        "shell",
        "unlink",
        &[Value::Array(vec![Value::Str("one".into())])],
        &Value::Struct(vec![]),
    )
    .expect("delete");
    assert_eq!(planned.calls[0].0, "shell.delete");
    assert!(
        plan(
            &registry,
            "Shell",
            "search_read",
            &[],
            &Value::Struct(vec![])
        )
        .is_err()
    );
}

#[tokio::test]
async fn a_real_xmlrpc_body_answers_version_and_refuses_a_password() {
    let app = door().await;
    let version = "<?xml version=\"1.0\"?>\n\
        <methodCall>\n\
        <methodName>version</methodName>\n\
        <params></params>\n\
        </methodCall>";
    let (status, body) = posted(&app, "/xmlrpc/2/common", version).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("<string>0.1.0</string>"), "{body}");
    assert!(body.contains("<name>protocol_version</name>"), "{body}");

    // The shape an existing XML-RPC client posts. The third argument is a
    // password.
    // No workspace was created, so opening a session would be a fault
    // about a missing tenant rather than a boolean false.
    let authenticate = "<?xml version='1.0'?>\n\
        <methodCall>\n\
        <methodName>authenticate</methodName>\n\
        <params>\n\
        <param><value><string>acme</string></value></param>\n\
        <param><value><string>ada@example.com</string></value></param>\n\
        <param><value><string>hunter2</string></value></param>\n\
        <param><value><struct></struct></value></param>\n\
        </params>\n\
        </methodCall>";
    let (status, body) = posted(&app, "/xmlrpc/2/common", authenticate).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("<boolean>0</boolean>"), "{body}");
    assert!(!body.contains("tenant.not_found"), "{body}");

    let execute = "<?xml version=\"1.0\"?>\n\
        <methodCall>\n\
        <methodName>execute_kw</methodName>\n\
        <params>\n\
        <param><value><string>acme</string></value></param>\n\
        <param><value><int>2</int></value></param>\n\
        <param><value><string>hunter2</string></value></param>\n\
        <param><value><string>partners</string></value></param>\n\
        <param><value><string>search_read</string></value></param>\n\
        <param><value><array><data>\n\
          <value><array><data></data></array></value>\n\
        </data></array></value></param>\n\
        <param><value><struct>\n\
          <member><name>limit</name><value><int>5</int></value></member>\n\
        </struct></value></param>\n\
        </params>\n\
        </methodCall>";
    let parsed = decode_call(execute).expect("the real body");
    assert_eq!(parsed.name, "execute_kw");
    assert_eq!(parsed.params[2], Value::Str("hunter2".into()));
    assert_eq!(parsed.params[4], Value::Str("search_read".into()));
    let (status, body) = posted(&app, "/xmlrpc/2/object", execute).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("identity.no_session"), "{body}");
    assert!(body.contains("<int>401</int>"), "{body}");
    assert!(!body.contains("tenant.not_found"), "{body}");

    let doctype = "<!DOCTYPE foo [<!ENTITY xxe \"boom\">]>\
        <methodCall><methodName>version</methodName></methodCall>";
    let (status, body) = posted(&app, "/xmlrpc/2/common", doctype).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("xmlrpc.bad_body"), "{body}");
}

#[tokio::test]
async fn search_read_calls_the_list_and_the_wrong_person_is_refused() {
    let db = Db::in_memory().await.expect("a database");
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("a workspace");
    let files = Store::in_memory();
    let ctx = Ctx::stranger(&db, &files, "acme")
        .await
        .expect("a stranger");
    let mut registry = Registry::new();
    registry
        .add([
            defined("shell.list", "shell.public", ActionKind::Read),
            defined("shell.update", "shell.write", ActionKind::Write),
        ])
        .expect("the actions");
    let domain = Value::Array(vec![Value::Array(vec![
        Value::Str("name".into()),
        Value::Str("=".into()),
        Value::Str("ada".into()),
    ])]);
    let kwargs = Value::Struct(vec![("limit".into(), Value::Int(3))]);
    let answer = run(
        &registry,
        &ctx,
        "public",
        "shell",
        "search_read",
        &[domain],
        &kwargs,
    )
    .await
    .expect("the list");
    let Value::Struct(members) = answer else {
        panic!("the list's own answer");
    };
    let query = members.iter().find(|(key, _)| key == "query");
    assert_eq!(query, Some(&("query".into(), Value::Str("ada".into()))));

    let wrong = run(
        &registry,
        &ctx,
        "someone-else",
        "shell",
        "search_read",
        &[],
        &Value::Struct(vec![]),
    )
    .await
    .expect_err("the wrong person");
    assert_eq!(wrong.code, "xmlrpc.not_the_key_s_user");
    assert_eq!(wrong.status, 403);

    let refused = run(
        &registry,
        &ctx,
        "public",
        "shell",
        "write",
        &[
            Value::Array(vec![Value::Str("one".into())]),
            Value::Struct(vec![]),
        ],
        &Value::Struct(vec![]),
    )
    .await
    .expect_err("a stranger may not write");
    assert_eq!(refused.code, "identity.no_session");
}
