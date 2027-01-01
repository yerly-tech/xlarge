//! A signature or a certificate, checked with no session (spec 098, spec 099).
//!
//! `GET /verify/signature/<id>` and `GET /verify/coa/<code>` on a workspace's
//! address. Each calls the public read of that name when the workspace has
//! the module. A build that has neither answers that this is not one of its
//! records. The page shows only the fields that read chose to show.

use std::net::SocketAddr;

use axum::Router;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use xlarge_door::http::Api;

pub fn router(api: Api) -> Router {
    Router::new()
        .route("/verify/{kind}/{code}", get(page))
        .route("/verify/signature/", get(empty_signature))
        .route("/verify/signature", get(empty_signature))
        .route_layer(axum::middleware::from_fn_with_state(
            api.clone(),
            xlarge_door::workspaces::one_turn_each,
        ))
        .with_state(api)
}

fn action_of(kind: &str) -> Option<&'static str> {
    match kind {
        "signature" => Some("esign.verify"),
        "coa" => Some("coa.verify"),
        "calibration" => Some("refstd.verify"),
        _ => None,
    }
}

/// The language the browser asks for, of the registry's (spec 210): the
/// platform's `negotiate` over `Accept-Language` alone, as a page a browser
/// opens carries no client header.
fn language(headers: &HeaderMap) -> String {
    xlarge_platform::i18n::negotiate_browser(headers)
        .tag
        .clone()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn word<'a>(dict: &'a serde_json::Value, key: &str) -> &'a str {
    // A build without the signature module still serves the missing page.
    static ENGLISH: std::sync::LazyLock<toml::Table> = std::sync::LazyLock::new(|| {
        toml::from_str(xlarge_module_esign::EN).expect("English verification dictionary")
    });
    dict[key]
        .as_str()
        .or_else(|| ENGLISH.get(key)?.as_str())
        .unwrap_or_default()
}

/// The only values the public HTML page may render.
const SHOWN: &[&str] = &[
    "companyName",
    "signerName",
    "meaning",
    "documentKind",
    "documentId",
    "number",
    "revision",
    "currentRevision",
    "lot",
    "day",
    "replaced",
    "at",
    "kind",
    "equipment",
    "algorithm",
    "digestAlgorithm",
    "digest",
    "key",
    "statement",
    "publicKey",
    "signature",
];

/// What only a checking program reads: shown last and in small print.
const FINE: &[&str] = &[
    "algorithm",
    "digestAlgorithm",
    "digest",
    "key",
    "statement",
    "publicKey",
    "signature",
];

fn shown_value(dict: &serde_json::Value, key: &str, value: &serde_json::Value) -> Option<String> {
    let text = match value {
        serde_json::Value::String(text) if !text.is_empty() => text,
        serde_json::Value::Number(number) => return Some(number.to_string()),
        serde_json::Value::Bool(flag) => return Some(flag.to_string()),
        _ => return None,
    };
    let prefix = match key {
        "meaning" => "esign.meaning",
        "documentKind" => "esign.kind",
        "kind" => "esign.signature_kind",
        "algorithm" | "digestAlgorithm" => "esign.algorithm",
        _ => return Some(text.clone()),
    };
    // A value this build has no word for is shown as it came.
    let label = word(dict, &format!("{prefix}.{text}"));
    Some(if label.is_empty() { text } else { label }.to_owned())
}

fn localized_rows(dict: &serde_json::Value, lang: &str, mut value: serde_json::Value) -> String {
    use xlarge_platform::cldr::{DateLength, date};
    if let Some(replaced) = value["replaced"].as_bool() {
        let key = if replaced {
            "esign.page.yes"
        } else {
            "esign.page.no"
        };
        value["replaced"] = word(dict, key).into();
    }
    if let Some(day) = value["day"]
        .as_str()
        .and_then(|day| day.parse::<chrono::NaiveDate>().ok())
    {
        value["day"] = date(
            lang,
            day.and_time(chrono::NaiveTime::MIN).and_utc(),
            "UTC",
            DateLength::Long,
        )
        .into();
    }
    if let Some(at) = value["at"]
        .as_str()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
    {
        let utc = at.to_utc();
        let day = date(lang, utc, "UTC", DateLength::Long);
        value["at"] = format!("{day} {}", utc.format("%H:%M:%S UTC")).into();
    }
    rows_of(dict, &value)
}

fn page_of(dict: &serde_json::Value, lang: &str, heading: &str, said: &str, rows: &str) -> String {
    let title = escaped(word(dict, "esign.page.title"));
    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\">\
         <title>{title}</title><style>\
         body{{font-family:system-ui,sans-serif;margin:0;padding:16px;color:#1f2937;background:#fff}}\
         main{{max-width:40rem}}\
         dt{{margin-top:12px;font-weight:600}}\
         dd{{margin:0;overflow-wrap:anywhere}}\
         .fine{{font-size:.75rem}}\
         </style></head><body><main>\
         <h1>{heading}</h1><p role=\"status\">{said}</p>{rows}</main></body></html>",
        lang = escaped(lang),
        heading = escaped(heading),
        said = escaped(said),
    )
}

fn rows_of(dict: &serde_json::Value, value: &serde_json::Value) -> String {
    let mut rows = String::from("<dl>");
    for &key in SHOWN {
        if key == "companyName" && !value[key].is_string() {
            continue;
        }
        let Some(text) = shown_value(dict, key, &value[key]) else {
            continue;
        };
        let label = word(dict, &format!("esign.page.{key}"));
        let class = if FINE.contains(&key) {
            " class=\"fine\""
        } else {
            ""
        };
        rows.push_str(&format!("<dt{class}>"));
        rows.push_str(&escaped(label));
        rows.push_str(&format!("</dt><dd{class}>"));
        rows.push_str(&escaped(&text));
        rows.push_str("</dd>");
    }
    rows.push_str("</dl>");
    rows
}

/// What the page says above the rows: the record is here, and how many ways a
/// signature is made. One from before is not called broken.
fn said(dict: &serde_json::Value, value: &serde_json::Value) -> String {
    let found = word(dict, "esign.page.found");
    let how = match value["ways"].as_str() {
        Some("two") => word(dict, "esign.page.two"),
        Some("one") => word(dict, "esign.page.one"),
        _ => return found.to_owned(),
    };
    format!("{found} {how}")
}

fn html(status: StatusCode, body: String) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("application/json"))
}

async fn empty_signature(headers: HeaderMap) -> Response {
    let dict = xlarge_door::product()
        .dictionary(&language(&headers))
        .unwrap_or_else(|_| serde_json::json!({}));
    missing(&headers, &dict)
}

fn missing(headers: &HeaderMap, dict: &serde_json::Value) -> Response {
    if wants_json(headers) {
        return (
            StatusCode::NOT_FOUND,
            [(header::CACHE_CONTROL, "no-store")],
            axum::Json(serde_json::json!({ "found": false })),
        )
            .into_response();
    }
    let said = word(dict, "esign.page.missing");
    html(
        StatusCode::NOT_FOUND,
        page_of(
            dict,
            &language(headers),
            word(dict, "esign.page.title"),
            said,
            "",
        ),
    )
}

/// `GET /verify/{kind}/{code}`. The code is a public id, never a bearer, and
/// it is not written to the log.
async fn page(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Path((kind, code)): Path<(String, String)>,
) -> Response {
    let lang = language(&headers);
    let dict = xlarge_door::product()
        .dictionary(&lang)
        .unwrap_or_else(|_| serde_json::json!({}));
    let Some(action) = action_of(&kind) else {
        return missing(&headers, &dict);
    };
    if code.is_empty() || code.len() > 80 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        return missing(&headers, &dict);
    }
    let tenant = match api.served.workspace_of(&headers) {
        Ok(tenant) => tenant,
        Err(_) => return missing(&headers, &dict),
    };
    let client = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|axum::Extension(ConnectInfo(at))| at),
    )
    .await;
    match xlarge_door::http::answer_a_stranger(
        &api.db,
        &api.files,
        &api.registry,
        tenant.as_str(),
        &client,
        action,
        serde_json::json!({ "id": code }),
    )
    .await
    {
        Ok(mut value) => {
            if wants_json(&headers) {
                // The stranger context has no browser language.
                if kind == "signature" && value["ways"] == "one" {
                    value["notice"] = word(&dict, "esign.page.one").into();
                }
                return (
                    StatusCode::OK,
                    [(header::CACHE_CONTROL, "no-store")],
                    axum::Json(value),
                )
                    .into_response();
            }
            let said = said(&dict, &value);
            html(
                StatusCode::OK,
                page_of(
                    &dict,
                    &lang,
                    word(&dict, "esign.page.title"),
                    &said,
                    &localized_rows(&dict, &lang, value),
                ),
            )
        }
        Err(err) if err.status == 404 || err.code == "action.unknown" => missing(&headers, &dict),
        // The record is here and what it says of itself is not what was signed.
        Err(err) if err.code == "esign.does_not_hold" => {
            tracing::warn!("a signature that does not hold was looked up");
            if wants_json(&headers) {
                return (
                    StatusCode::CONFLICT,
                    [(header::CACHE_CONTROL, "no-store")],
                    axum::Json(serde_json::json!({ "found": true, "holds": false })),
                )
                    .into_response();
            }
            html(
                StatusCode::CONFLICT,
                page_of(
                    &dict,
                    &lang,
                    word(&dict, "esign.page.title"),
                    word(&dict, "esign.does_not_hold"),
                    "",
                ),
            )
        }
        Err(err) => {
            tracing::warn!(code = %err.code, "a verification was not answered");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this page answered for each `Accept-Language` before the
    /// platform's `negotiate` (spec 210 step 1); the move keeps every answer.
    #[test]
    fn the_verify_page_s_language_answers_what_it_answered_before() {
        let cases: [(Option<&str>, &str); 14] = [
            (None, "en"),
            (Some(""), "en"),
            (Some("tr"), "tr"),
            (Some("TR"), "tr"),
            (Some(" de "), "de"),
            (Some("tr-TR,tr;q=0.9,en-US;q=0.8,en;q=0.7"), "tr"),
            (Some("de-DE,de;q=0.9,en;q=0.8"), "de"),
            (Some("de-CH"), "de"),
            (Some("en-GB,en;q=0.9"), "en"),
            (Some("fr-FR,fr;q=0.9,de;q=0.8"), "de"),
            (Some("fr"), "en"),
            (Some("pt-BR,pt;q=0.9"), "en"),
            (Some("*"), "en"),
            (Some("zz, tr"), "tr"),
        ];
        for (asked, answered) in cases {
            let mut headers = HeaderMap::new();
            if let Some(asked) = asked {
                headers.insert(
                    axum::http::header::ACCEPT_LANGUAGE,
                    asked.parse().expect("a header value"),
                );
            }
            assert_eq!(language(&headers), answered, "{asked:?}");
        }
    }

    /// The page says an older revision was replaced, and it does not print a
    /// customer or a result the action happened to answer (spec 099).
    #[test]
    fn a_replaced_certificate_says_so_and_leaves_the_customer_off() {
        let value = serde_json::json!({
            "number": "COA-000001",
            "revision": 1,
            "currentRevision": 2,
            "lot": "PAINT-1-B7",
            "day": "2026-10-22",
            "replaced": true,
            "customer": "Acme Kimya",
            "frozen": "7.1 ± 0.2",
        });
        let dict = serde_json::json!({});
        let rows = rows_of(&dict, &value);
        assert!(rows.contains("Replaced"));
        assert!(rows.contains(">true<"));
        assert!(rows.contains("COA-000001"));
        assert!(rows.contains("PAINT-1-B7"));
        assert!(!rows.contains("Acme"));
        assert!(!rows.contains("7.1"));
        let page = page_of(
            &dict,
            "en",
            "Verification",
            "This record is this workspace's.",
            &rows,
        );
        assert!(page.contains("Replaced"));
        assert!(page.contains("<html lang=\"en\">"));
        assert!(!page.contains("Acme"));
        assert!(!page.contains("7.1"));
    }

    /// A calibration certificate is checked by its own kind. The page names
    /// the instrument and leaves the customer off (spec 105).
    #[test]
    fn a_calibration_check_names_the_instrument_and_leaves_the_customer_off() {
        assert_eq!(action_of("calibration"), Some("refstd.verify"));
        let value = serde_json::json!({
            "number": "CAL-000001",
            "revision": 1,
            "currentRevision": 1,
            "lot": "BAL-1",
            "equipment": "BAL-1",
            "day": "2026-10-22",
            "replaced": false,
            "customer": "Acme Kimya",
        });
        let rows = rows_of(&serde_json::json!({}), &value);
        assert!(rows.contains("Instrument"));
        assert!(rows.contains("BAL-1"));
        assert!(rows.contains("CAL-000001"));
        assert!(!rows.contains("Acme"));
    }

    #[test]
    fn a_public_check_reads_like_the_document_in_each_language() {
        for (language, date) in [
            ("tr", "9 Ocak 2026"),
            ("en", "January 9, 2026"),
            ("de", "9. Januar 2026"),
        ] {
            let dict = crate::modules::dictionary(language).unwrap();
            for flag in [true, false] {
                let value = serde_json::json!({
                    "companyName": "A & <B>", "company": "internal-key",
                    "replaced": flag, "day": "2026-01-09", "kind": "ordinary",
                    "documentKind": "report", "meaning": "approved",
                    "customer": "private", "state": "draft", "address": "private",
                    "frozen": {"companyName":"private"}, "result": "private"
                });
                let rows = localized_rows(&dict, language, value);
                assert!(rows.contains("A &amp; &lt;B&gt;"), "{rows}");
                assert!(rows.contains(date), "{rows}");
                for key in [
                    "esign.signature_kind.ordinary",
                    "esign.kind.report",
                    "esign.meaning.approved",
                    if flag {
                        "esign.page.yes"
                    } else {
                        "esign.page.no"
                    },
                ] {
                    assert!(
                        rows.contains(&format!(">{}<", dict[key].as_str().unwrap())),
                        "{rows}"
                    );
                }
                for denied in ["private", "internal-key", "draft", ">true<", ">false<"] {
                    assert!(!rows.contains(denied), "{rows}");
                }
            }
        }
    }

    /// A value this build has no word for is shown as it came. Left out, the
    /// page would be silent about something the record does say.
    #[test]
    fn a_value_without_a_word_shows_its_code() {
        for language in ["tr", "en", "de"] {
            let dict = crate::modules::dictionary(language).unwrap();
            let value = serde_json::json!({
                "meaning": "witnessed", "documentKind": "waybill", "kind": "<advanced>",
            });
            let rows = localized_rows(&dict, language, value);
            for (key, code) in [
                ("meaning", "witnessed"),
                ("documentKind", "waybill"),
                ("kind", "&lt;advanced&gt;"),
            ] {
                let label = word(&dict, &format!("esign.page.{key}"));
                assert!(
                    rows.contains(&format!("<dt>{label}</dt><dd>{code}</dd>")),
                    "{rows}"
                );
            }
        }
    }

    /// A signature made two ways says so in plain words, and one from before
    /// says how it was made and is not called broken. The algorithms are named
    /// in small print.
    #[test]
    fn the_page_says_how_many_ways_a_document_is_signed() {
        // turkish-on-purpose: the sentences the public page shows, written out
        // here so that a dictionary that says something else is noticed.
        for (language, two, one) in [
            (
                "tr",
                "Bu belge iki ayrı yöntemle imzalandı. İmza ancak ikisi de doğru çıkarsa geçerlidir.",
                "Bu belge eski yöntemle imzalandı. İmzayı ancak belgenin aslıyla doğrulayabilirsiniz.",
            ),
            (
                "en",
                "This document is signed two ways. The signature is good only when both are.",
                "This document was signed one way, using the earlier method. The signature can be checked only with the original document.",
            ),
            (
                "de",
                "Dieses Dokument ist auf zwei Wegen signiert. Die Signatur gilt nur, wenn beide stimmen.",
                "Dieses Dokument wurde nach dem früheren Verfahren signiert. Die Signatur lässt sich nur zusammen mit dem Originaldokument prüfen.",
            ),
        ] {
            let dict = crate::modules::dictionary(language).unwrap();
            for (ways, sentence, algorithm, names) in [
                (
                    "two",
                    two,
                    "ecdsa-p384-sha384+ml-dsa-65",
                    "ECDSA P-384 (SHA-384) + ML-DSA-65",
                ),
                ("one", one, "ed25519", "Ed25519"),
            ] {
                let value = serde_json::json!({
                    "ways": ways, "algorithm": algorithm, "digestAlgorithm": "sha256",
                });
                assert!(said(&dict, &value).ends_with(sentence), "{language} {ways}");
                let rows = localized_rows(&dict, language, value);
                assert!(
                    rows.contains(&format!("<dd class=\"fine\">{names}</dd>")),
                    "{rows}"
                );
                assert!(rows.contains("<dd class=\"fine\">SHA-256</dd>"), "{rows}");
            }
            let certificate = serde_json::json!({ "number": "COA-000001" });
            assert_eq!(said(&dict, &certificate), word(&dict, "esign.page.found"));
        }
    }

    /// The page does not have the document in front of its reader, so it says
    /// the record is here and nothing about the paper being genuine.
    #[test]
    fn the_page_claims_no_more_than_that_the_record_is_here() {
        // turkish-on-purpose: the sentence the public page shows in Turkish.
        for (language, sentence) in [
            ("tr", "Bu kayıt bulundu."),
            ("en", "This record was found."),
            ("de", "Dieser Eintrag wurde gefunden."),
        ] {
            let dict = crate::modules::dictionary(language).unwrap();
            assert_eq!(word(&dict, "esign.page.found"), sentence);
        }
    }
}
