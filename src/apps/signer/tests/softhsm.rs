//! The local signer against a real PKCS#11 module (spec 159).
//!
//! Ignored unless `SOFTHSM2_MODULE` points at a module, so `just test` stays
//! green where SoftHSM is absent. The throwaway token's `SOFTHSM2_CONF` is
//! set in this process. Nothing here calls a timestamp server or a provider.

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use x509_parser::prelude::FromDer;
use x509_parser::prelude::X509Certificate;
use xlsigner::{Confirm, Helper, Pkcs11Card};

const ORIGIN: &str = "https://xl.example.test";
const NAMED: &str = "10000000146";
const AT: i64 = 1_700_000_000;
const QC_STATEMENTS: &[u64] = &[1, 3, 6, 1, 5, 5, 7, 1, 3];
const QC_STATEMENTS_DER: &[u8] = &[
    0x30, 0x0a, 0x30, 0x08, 0x06, 0x06, 0x04, 0x00, 0x8e, 0x46, 0x01, 0x01,
];
const SERIAL_NUMBER: &[u64] = &[2, 5, 4, 5];
const PIN: &str = "1234";

struct Cleanup {
    dir: PathBuf,
    /// The token folder is removed only after the module has been finalized.
    /// Deleting it while SoftHSM is still loaded faults the process.
    release: bool,
}

impl Drop for Cleanup {
    // unsafe_code: clears SOFTHSM2_CONF after the test; env::remove_var is unsafe in Rust 2024.
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the test that set SOFTHSM2_CONF is the only reader in this
        // process, and this drop is that test ending.
        unsafe {
            std::env::remove_var("SOFTHSM2_CONF");
        }
        if self.release {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// The window's answers, in order. A page cannot supply these.
struct Answers {
    left: Mutex<Vec<bool>>,
    seen: Mutex<Vec<String>>,
}

impl Answers {
    fn new(left: Vec<bool>) -> Self {
        Self {
            left: Mutex::new(left),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("the answer lock").clone()
    }
}

impl Confirm for Answers {
    fn confirm(&self, document_name: &str) -> bool {
        self.seen
            .lock()
            .expect("the answer lock")
            .push(document_name.to_string());
        let mut left = self.left.lock().expect("the answer lock");
        if left.is_empty() {
            return false;
        }
        left.remove(0)
    }
}

struct Good;

impl xlarge_qualified::Revocation for Good {
    fn ocsp(&self, _cert_der: &[u8]) -> Option<xlarge_qualified::Revoked> {
        Some(xlarge_qualified::Revoked::Good)
    }

    fn crl(&self, _cert_der: &[u8]) -> Option<xlarge_qualified::Revoked> {
        None
    }
}

struct Fixture {
    root: Vec<u8>,
    cert: Vec<u8>,
    pkcs8: Vec<u8>,
    point: Vec<u8>,
}

fn fixture() -> Fixture {
    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, CustomExtension, DnType, IsCa,
        KeyPair, KeyUsagePurpose,
    };
    let root_key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a root key");
    let mut ca = CertificateParams::default();
    ca.distinguished_name = rcgen::DistinguishedName::new();
    ca.distinguished_name
        .push(DnType::CommonName, "fixture BTK root");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let issuer = CertifiedIssuer::self_signed(ca, root_key).expect("a root");
    let root = issuer.der().to_vec();
    let mut leaf = CertificateParams::default();
    leaf.distinguished_name = rcgen::DistinguishedName::new();
    leaf.distinguished_name
        .push(DnType::CommonName, "fixture signer");
    leaf.distinguished_name
        .push(DnType::CustomDnType(SERIAL_NUMBER.to_vec()), NAMED);
    leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    leaf.custom_extensions
        .push(CustomExtension::from_oid_content(
            QC_STATEMENTS,
            QC_STATEMENTS_DER.to_vec(),
        ));
    let leaf_key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a leaf key");
    let cert = leaf
        .signed_by(&leaf_key, &issuer)
        .expect("a leaf")
        .der()
        .to_vec();
    let point = p256_point(&cert);
    Fixture {
        root,
        cert,
        pkcs8: leaf_key.serialized_der().to_vec(),
        point,
    }
}

fn p256_point(cert_der: &[u8]) -> Vec<u8> {
    let (_, cert) = X509Certificate::from_der(cert_der).expect("the fixture certificate parses");
    cert.public_key().subject_public_key.data.to_vec()
}

/// A catalog, a page tree and one page. The PDF check reads a classic
/// cross-reference, which is all this file has.
fn one_page() -> Vec<u8> {
    let objects: [&[u8]; 3] = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0u32];
    for (index, body) in objects.iter().enumerate() {
        offsets.push(pdf.len() as u32);
        let id = index + 1;
        pdf.extend(format!("{id} 0 obj\n").into_bytes());
        pdf.extend_from_slice(body);
        pdf.extend(b"\nendobj\n");
    }
    let xref_at = pdf.len();
    pdf.extend(format!("xref\n0 {}\n", offsets.len()).into_bytes());
    for (index, offset) in offsets.iter().enumerate() {
        if index == 0 {
            pdf.extend(b"0000000000 65535 f \n");
        } else {
            pdf.extend(format!("{offset:010} 00000 n \n").into_bytes());
        }
    }
    pdf.extend(b"trailer\n");
    pdf.extend(format!("<< /Size {} /Root 1 0 R >>\n", offsets.len()).into_bytes());
    pdf.extend(format!("startxref\n{xref_at}\n%%EOF\n").into_bytes());
    pdf
}

fn softhsm_util() -> Option<PathBuf> {
    if let Some(found) = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|dir| {
            let candidate = dir.join("softhsm2-util");
            candidate.is_file().then_some(candidate)
        })
    }) {
        return Some(found);
    }
    let brew = PathBuf::from("/opt/homebrew/bin/softhsm2-util");
    brew.is_file().then_some(brew)
}

fn init_token(dir: &Path) -> PathBuf {
    let util = softhsm_util().expect("softhsm2-util is installed");
    let tokens = dir.join("tokens");
    std::fs::create_dir_all(&tokens).expect("a token folder");
    let conf = dir.join("softhsm2.conf");
    std::fs::write(
        &conf,
        format!(
            "directories.tokendir = {}\nobjectstore.backend = file\nlog.level = ERROR\n",
            tokens.display()
        ),
    )
    .expect("the token config");
    let output = Command::new(util)
        .env("SOFTHSM2_CONF", &conf)
        .args([
            "--init-token",
            "--free",
            "--label",
            "xlarge-signer-test",
            "--pin",
            PIN,
            "--so-pin",
            PIN,
        ])
        .output()
        .expect("softhsm2-util ran");
    assert!(
        output.status.success(),
        "softhsm2-util --init-token failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    conf
}

fn signature_matches(cert_der: &[u8], digest: &[u8; 32], signature: &[u8]) -> bool {
    let Ok((_, cert)) = X509Certificate::from_der(cert_der) else {
        return false;
    };
    let Ok(imported) =
        aws_lc_rs::digest::Digest::import_less_safe(digest, &aws_lc_rs::digest::SHA256)
    else {
        return false;
    };
    aws_lc_rs::signature::UnparsedPublicKey::new(
        &aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1,
        cert.public_key().raw,
    )
    .verify_digest(&imported, signature)
    .is_ok()
}

fn client() -> reqwest::Client {
    // No idle connection left behind, so stopping the signer does not wait
    // on a keep-alive the test has already finished with.
    reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .pool_max_idle_per_host(0)
        .build()
        .expect("a client")
}

async fn post_json(
    url: String,
    extra: &[(&str, String)],
    body: serde_json::Value,
) -> (reqwest::StatusCode, serde_json::Value) {
    let mut request = client()
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_string());
    for (name, value) in extra {
        request = request.header(*name, value);
    }
    let response = request.send().await.expect("post");
    let status = response.status();
    let text = response.text().await.expect("text");
    let body = serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({ "raw": text }));
    (status, body)
}

async fn get_json(
    url: String,
    extra: &[(&str, String)],
) -> (reqwest::StatusCode, serde_json::Value) {
    let mut request = client().get(url);
    for (name, value) in extra {
        request = request.header(*name, value);
    }
    let response = request.send().await.expect("get");
    let status = response.status();
    let text = response.text().await.expect("text");
    let body = serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({ "raw": text }));
    (status, body)
}

fn local_headers(port: u16, origin: &str) -> Vec<(&'static str, String)> {
    vec![
        ("origin", origin.into()),
        ("host", format!("127.0.0.1:{port}")),
    ]
}

#[tokio::test]
// unsafe_code: SoftHSM reads SOFTHSM2_CONF; env::set_var is unsafe in Rust 2024.
#[allow(unsafe_code)]
async fn the_local_signer_against_softhsm() {
    let Ok(module) = std::env::var("SOFTHSM2_MODULE") else {
        eprintln!("SOFTHSM2_MODULE is unset; the SoftHSM signer test is ignored");
        return;
    };
    let module = PathBuf::from(module);
    if !module.is_file() {
        eprintln!("SOFTHSM2_MODULE does not point at a module; the SoftHSM signer test is ignored");
        return;
    }

    let made = fixture();
    assert_eq!(made.point.len(), 65, "the certificate holds a P-256 point");
    assert_eq!(made.point[0], 0x04);
    let pdf = one_page();
    let revocation = Good;
    let digest_bytes =
        xlarge_qualified::card_digest(&pdf, AT, &made.cert, &revocation).expect("the card digest");
    let digest_hex = hex::encode(digest_bytes);

    let dir = std::env::temp_dir().join(format!(
        "xlarge-signer-softhsm-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("a folder");
    let mut cleanup = Cleanup {
        dir: dir.clone(),
        release: true,
    };
    let conf = init_token(&dir);
    // SAFETY: this test is the only thread in this process that reads
    // SOFTHSM2_CONF. Cleanup removes it when the test ends.
    unsafe {
        std::env::set_var("SOFTHSM2_CONF", &conf);
    }

    let card = Pkcs11Card::open(&module, PIN).expect("the token opens");
    cleanup.release = false;
    card.import_p256_for_tests(&made.pkcs8, &made.point, &made.cert)
        .expect("the key and the certificate are on the token");
    // Refuse the first document, then confirm the second.
    let window = Arc::new(Answers::new(vec![false, true]));
    let started = Helper::new(
        vec![ORIGIN.into()],
        Arc::clone(&window) as Arc<dyn Confirm>,
        Arc::new(card),
    )
    .start()
    .await
    .expect("the signer listens");

    assert_eq!(
        started.addr.ip(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        "the signer listens on 127.0.0.1 only"
    );
    let health = client()
        .get(format!("http://{}/health", started.addr))
        .send()
        .await
        .expect("health")
        .text()
        .await
        .expect("text");
    assert_eq!(health, "ok");

    let port = started.addr.port();
    let (status, body) = post_json(
        format!("http://{}/pair", started.addr),
        &local_headers(port, "https://evil.example"),
        serde_json::json!({ "code": "00" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["error"].as_str(),
        Some("this page is not allowed to use the signer")
    );
    assert!(
        started.session.code().is_some(),
        "a wrong origin spends nothing"
    );

    let code = started.session.code().expect("a pairing code");
    let (status, body) = post_json(
        format!("http://{}/pair", started.addr),
        &local_headers(port, ORIGIN),
        serde_json::json!({ "code": code }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    let token = body["token"].as_str().expect("a token").to_string();

    let (status, body) = post_json(
        format!("http://{}/pair", started.addr),
        &local_headers(port, ORIGIN),
        serde_json::json!({ "code": code }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["error"].as_str(),
        Some("this session is already paired")
    );

    let mut headers = local_headers(port, ORIGIN);
    headers.push(("authorization", format!("Bearer {token}")));
    let (status, body) = get_json(format!("http://{}/certificate", started.addr), &headers).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(
        body["certificate"].as_str(),
        Some(hex::encode(&made.cert).as_str()),
        "the token returned the fixture certificate"
    );

    let (status, body) = post_json(
        format!("http://{}/sign", started.addr),
        &headers,
        serde_json::json!({
            "document_name": "Report R-0001",
            "digest": digest_hex,
        }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"].as_str(), Some("the person did not confirm"));
    assert!(
        body.get("signature").is_none(),
        "no confirmation, no signature"
    );

    let (status, body) = post_json(
        format!("http://{}/sign", started.addr),
        &headers,
        serde_json::json!({
            "document_name": "Report R-0001",
            "digest": digest_hex,
        }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(window.seen(), ["Report R-0001", "Report R-0001"]);
    let signature = hex::decode(body["signature"].as_str().expect("a signature")).expect("hex");
    assert!(
        signature_matches(&made.cert, &digest_bytes, &signature),
        "the signature verifies against the certificate"
    );
    assert!(body.get("private_key").is_none());
    assert!(body.get("pin").is_none());
    assert!(
        !signature
            .windows(made.pkcs8.len())
            .any(|window| window == made.pkcs8),
        "the signature is not the private key"
    );
    started.stop().await;
    cleanup.release = true;

    let tsa_key =
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a timestamp key");
    let mut tsa = rcgen::CertificateParams::default();
    tsa.distinguished_name = rcgen::DistinguishedName::new();
    tsa.distinguished_name
        .push(rcgen::DnType::CommonName, "fixture timestamp");
    let tsa_cert = tsa.self_signed(&tsa_key).expect("a timestamp certificate");
    let timestamp =
        xlarge_qualified::FakeTimestamp::with_key(tsa_key.serialized_der(), tsa_cert.der())
            .expect("a timestamp");
    let presented = xlarge_qualified::Presented::new(signature);
    let signers = xlarge_qualified::SignerList::new(vec![xlarge_qualified::Signer {
        person: "Ada".into(),
        national_id: NAMED.into(),
        kind: xlarge_qualified::DocumentKind::Report,
    }]);
    let roots = xlarge_qualified::Roots::treating(&[&made.root]);
    let chain: &[&[u8]] = &[&made.root];
    let issued = xlarge_qualified::issue(xlarge_qualified::Request {
        pdf: &pdf,
        cert_der: &made.cert,
        chain,
        roots: &roots,
        signers: &signers,
        kind: xlarge_qualified::DocumentKind::Report,
        at: AT,
        revocation: &revocation,
        card: &presented,
        timestamp: &timestamp,
    })
    .expect("the signature embeds");
    xlarge_qualified::check_signed_pdf(&issued.pdf).expect("the pdf check accepts the signature");
    assert!(
        !issued
            .pdf
            .windows(made.pkcs8.len())
            .any(|window| window == made.pkcs8),
        "the private key is not in the file"
    );
}

#[path = "../../../http_settings.rs"]
mod http_settings;

#[tokio::test]
async fn http_settings_are_explicit() {
    http_settings::check(async |url| {
        let _ = client().get(url).send().await;
    })
    .await;
}
