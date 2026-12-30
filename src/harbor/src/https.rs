//! HTTPS on every path (spec 182, task 7).
//!
//! A public name uses ACME. A name that is not public uses Caddy's internal
//! CA, and `trust --export` writes that root for the other office PCs. A
//! machine behind NAT uses DNS-01: the Cloudflare call is a value, and the
//! only sender a test builds is a fake. When 80 and 443 are already taken,
//! Caddy listens on the side ports and the existing proxy gets a snippet.
//!
//! Nothing here opens a socket. A real machine sends the DNS call through
//! [`crate::system::System::run`], the same way a release manifest is fetched.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::install;
use crate::plan::Language;
use crate::private::{self, Holds};
use crate::strings;
use crate::system::System;
use crate::{Error, windows_native};

/// How this install gets a certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpsMode {
    /// ACME, HTTP-01 then TLS-ALPN-01. The Caddyfile install already writes.
    Public,
    /// Caddy's internal CA. The office imports the root.
    Internal,
    /// DNS-01. `provider` is `cloudflare` in this slice. The token is a file.
    Dns01 {
        /// The DNS provider's name.
        provider: String,
    },
    /// Caddy listens beside the web server that already holds 80 and 443.
    BehindProxy {
        /// The HTTP port Caddy binds.
        http_port: u16,
        /// The HTTPS port, when Caddy itself terminates TLS.
        https_port: u16,
    },
}

impl HttpsMode {
    /// The word a report uses.
    pub fn code(&self) -> &'static str {
        match self {
            HttpsMode::Public => "public",
            HttpsMode::Internal => "internal",
            HttpsMode::Dns01 { .. } => "dns01",
            HttpsMode::BehindProxy { .. } => "proxy",
        }
    }
}

/// The Caddyfile for one mode. The public mode is the file install already
/// writes, so a golden test of that file stays put.
pub fn caddyfile(mode: &HttpsMode, domain: &str, email: &str, upstream: &str) -> String {
    match mode {
        HttpsMode::Public => format!(
            "{{\n    email {email}\n}}\n\n{domain} {{\n    encode gzip zstd\n    reverse_proxy {upstream}\n}}\n"
        ),
        HttpsMode::Internal => format!(
            "{{\n    email {email}\n}}\n\n{domain} {{\n    tls internal\n    encode gzip zstd\n    reverse_proxy {upstream}\n}}\n"
        ),
        HttpsMode::Dns01 { provider } => format!(
            "{{\n    email {email}\n}}\n\n{domain} {{\n    tls {{\n        dns {provider} {{env.CF_API_TOKEN}}\n    }}\n    encode gzip zstd\n    reverse_proxy {upstream}\n}}\n"
        ),
        HttpsMode::BehindProxy { http_port, .. } => format!(
            "{{\n    email {email}\n    auto_https off\n}}\n\n:{http_port} {{\n    encode gzip zstd\n    reverse_proxy {upstream}\n}}\n"
        ),
    }
}

/// Where a DNS-01 token is written. Caddy reads the environment variable; the
/// Caddyfile never contains the token.
pub fn token_path(install_dir: &Path) -> PathBuf {
    install_dir.join("secrets").join("cloudflare.token")
}

/// Write the token so only its owner can read it. An empty token is refused.
pub fn write_token(install_dir: &Path, token: &str) -> Result<PathBuf, Error> {
    let token = token.trim();
    if token.is_empty() || token.chars().any(char::is_control) {
        return Err(Error::Usage(
            "the DNS token is empty, or it contains a control character".into(),
        ));
    }
    let path = token_path(install_dir);
    if let Some(secrets) = path.parent() {
        private::look(secrets, Holds::Secrets)?;
        std::fs::create_dir_all(secrets).map_err(|source| Error::Io {
            path: secrets.to_path_buf(),
            source,
        })?;
    }
    install::write_private(&path, token.as_bytes())?;
    Ok(path)
}

/// What `trust --export` wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportedTrust {
    /// The root certificate.
    pub root: PathBuf,
    /// The one-page guide, in English.
    pub guide_en: PathBuf,
    /// The same guide, in Turkish.
    pub guide_tr: PathBuf,
}

/// Write the internal root and a one-page guide in Turkish and English.
///
/// `root` is the certificate bytes. This does not read Caddy's data folder
/// and does not install the root: installing is the trust-store command each
/// operating system already has.
pub fn export_trust(root: &[u8], dest: &Path) -> Result<ExportedTrust, Error> {
    if root.is_empty() {
        return Err(Error::Usage(
            "the internal root certificate is empty".into(),
        ));
    }
    std::fs::create_dir_all(dest).map_err(|source| Error::Io {
        path: dest.to_path_buf(),
        source,
    })?;
    let exported = ExportedTrust {
        root: dest.join("root.crt"),
        guide_en: dest.join("GUIDE.en.md"),
        guide_tr: dest.join("GUIDE.tr.md"),
    };
    std::fs::write(&exported.root, root).map_err(|source| Error::Io {
        path: exported.root.clone(),
        source,
    })?;
    write_guide(&exported.guide_en, Language::En)?;
    write_guide(&exported.guide_tr, Language::Tr)?;
    Ok(exported)
}

fn write_guide(path: &Path, language: Language) -> Result<(), Error> {
    let title = strings::say(language, "harbor.https.guide.title", &[]);
    let body = strings::say(language, "harbor.https.guide.body", &[]);
    let text = format!("# {title}\n\n{body}\n");
    std::fs::write(path, text).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// The code a screen uses for an ACME failure, in plain words.
pub fn acme_code(kind: &str) -> &'static str {
    match kind {
        "no-a" => "harbor.https.acme.no_a",
        "port-80" => "harbor.https.acme.port_80",
        "wrong-ip" => "harbor.https.acme.wrong_ip",
        _ => "harbor.https.acme.other",
    }
}

/// One TXT record a DNS-01 challenge asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxtRecord {
    /// `_acme-challenge.xl.example.com`.
    pub name: String,
    /// The challenge value.
    pub content: String,
}

/// The DNS provider Harbor asks. A test uses [`MemoryDns`] or
/// [`CloudflareDns`] over a fake HTTP sender.
pub trait DnsProvider {
    /// Create or replace one TXT record.
    fn upsert_txt(&mut self, record: &TxtRecord) -> Result<(), String>;
}

/// The records a test asked for. Nothing is sent.
#[derive(Debug, Default)]
pub struct MemoryDns {
    /// Every record `upsert_txt` accepted, in order.
    pub records: Vec<TxtRecord>,
}

impl DnsProvider for MemoryDns {
    fn upsert_txt(&mut self, record: &TxtRecord) -> Result<(), String> {
        if record.name.is_empty() || record.content.is_empty() {
            return Err("the TXT record needs a name and a value".into());
        }
        self.records.push(record.clone());
        Ok(())
    }
}

/// One HTTP call, as values. Building it does not send it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudflareCall {
    /// `POST`.
    pub method: String,
    /// The Cloudflare URL, with the zone id in it.
    pub url: String,
    /// `Authorization` value. The token is here and nowhere else.
    pub authorization: String,
    /// The JSON body.
    pub body: String,
}

/// The POST that creates one TXT record. The token is the header only.
pub fn cloudflare_txt(
    token: &str,
    zone_id: &str,
    record: &TxtRecord,
) -> Result<CloudflareCall, Error> {
    if token.is_empty() || zone_id.is_empty() {
        return Err(Error::Usage(
            "the DNS token and the zone id are both needed".into(),
        ));
    }
    if zone_id
        .chars()
        .any(|character| !character.is_ascii_alphanumeric())
    {
        return Err(Error::Usage("the zone id is letters and digits".into()));
    }
    let body = serde_json::json!({
        "type": "TXT",
        "name": record.name,
        "content": record.content,
        "ttl": 120,
    });
    Ok(CloudflareCall {
        method: "POST".into(),
        url: format!("https://api.cloudflare.com/client/v4/zones/{zone_id}/dns_records"),
        authorization: format!("Bearer {token}"),
        body: body.to_string(),
    })
}

/// Something that sends one call and returns the response body.
pub trait Http {
    /// Send `call`. A test records it and returns a canned body.
    fn send(&mut self, call: &CloudflareCall) -> Result<String, String>;
}

/// Cloudflare's API, over whatever [`Http`] the caller has.
pub struct CloudflareDns<H> {
    http: H,
    token: String,
    zone_id: String,
}

impl<H> CloudflareDns<H> {
    /// An API client. `token` is the contents of the secret file.
    pub fn new(http: H, token: impl Into<String>, zone_id: impl Into<String>) -> Self {
        Self {
            http,
            token: token.into(),
            zone_id: zone_id.into(),
        }
    }
}

impl<H: Http> DnsProvider for CloudflareDns<H> {
    fn upsert_txt(&mut self, record: &TxtRecord) -> Result<(), String> {
        let call = cloudflare_txt(&self.token, &self.zone_id, record)
            .map_err(|error| error.to_string())?;
        let response = self
            .http
            .send(&call)
            .map_err(|error| hide_token(&self.token, error))?;
        if !response.contains("\"success\":true") && !response.contains("\"success\": true") {
            return Err(hide_token(
                &self.token,
                format!("the DNS provider refused the record: {response}"),
            ));
        }
        Ok(())
    }
}

/// `curl` through the machine trait. Tests pass a fake machine, so curl is
/// not started and no address is resolved.
pub struct CurlHttp<'a> {
    system: &'a dyn System,
}

impl<'a> CurlHttp<'a> {
    /// Curl on this machine.
    pub fn new(system: &'a dyn System) -> Self {
        Self { system }
    }
}

impl Http for CurlHttp<'_> {
    fn send(&mut self, call: &CloudflareCall) -> Result<String, String> {
        self.system.run(
            "curl",
            &[
                "-fsSL",
                "--max-time",
                "60",
                "-X",
                &call.method,
                "-H",
                &format!("Authorization: {}", call.authorization),
                "-H",
                "Content-Type: application/json",
                "--data",
                &call.body,
                &call.url,
            ],
        )
    }
}

fn hide_token(token: &str, message: String) -> String {
    if token.is_empty() {
        message
    } else {
        message.replace(token, "[redacted]")
    }
}

/// The snippet for the proxy that already holds 80 and 443.
pub fn proxy_snippet(kind: &str) -> Option<String> {
    let holders = [windows_native::WebPort {
        port: 443,
        process: match kind {
            "iis" => "w3wp.exe".into(),
            "nginx" => "nginx".into(),
            "apache" => "httpd".into(),
            _ => return None,
        },
    }];
    windows_native::reverse_proxy(&holders).map(|choice| choice.snippet)
}

/// How long a DNS call may take. Named so a test can see the bound.
pub const DNS_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeSystem;
    use std::cell::RefCell;

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "harbor-https-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("temp folder");
        folder
    }

    #[test]
    fn the_public_file_is_the_one_install_already_writes() {
        let text = caddyfile(
            &HttpsMode::Public,
            "xl.example.com",
            "admin@example.com",
            "server:3001",
        );
        assert_eq!(text, include_str!("golden/Caddyfile"));
    }

    #[test]
    fn an_internal_name_uses_the_internal_ca() {
        let text = caddyfile(
            &HttpsMode::Internal,
            "erp.local",
            "admin@example.com",
            "server:3001",
        );
        assert!(text.contains("tls internal"));
        assert!(!text.contains("dns "));
        assert!(text.contains("erp.local"));
    }

    #[test]
    fn dns01_names_the_plugin_and_not_the_token() {
        let text = caddyfile(
            &HttpsMode::Dns01 {
                provider: "cloudflare".into(),
            },
            "xl.example.com",
            "admin@example.com",
            "127.0.0.1:3001",
        );
        assert!(text.contains("dns cloudflare {env.CF_API_TOKEN}"));
        assert!(!text.contains("secret-token"));
    }

    #[test]
    fn the_token_file_is_private_and_an_empty_token_is_refused() {
        let folder = temp_folder("token");
        let kept = folder.join("kept");
        std::fs::write(&kept, "kept").expect("a file");
        std::fs::create_dir(folder.join("secrets")).expect("secrets");
        std::fs::hard_link(&kept, token_path(&folder)).expect("a second name");
        let path = write_token(&folder, "secret-token").expect("written");
        assert_eq!(std::fs::read(&kept).expect("kept"), b"kept");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read").trim(),
            "secret-token"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(write_token(&folder, "  ").is_err());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn trust_export_writes_the_root_and_both_guides() {
        let folder = temp_folder("export");
        let exported = export_trust(b"-----BEGIN CERT-----\nMIIB\n", &folder).expect("export");
        assert_eq!(
            std::fs::read(&exported.root).expect("root"),
            b"-----BEGIN CERT-----\nMIIB\n"
        );
        let english = std::fs::read_to_string(&exported.guide_en).expect("en");
        let turkish = std::fs::read_to_string(&exported.guide_tr).expect("tr");
        assert!(english.contains("update-ca-certificates"));
        assert!(english.contains("security add-trusted-cert"));
        assert!(english.contains("certutil -addstore Root"));
        assert!(turkish.contains("update-ca-certificates"));
        assert_ne!(english, turkish);
        assert!(export_trust(b"", &folder).is_err());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_acme_failure_is_a_sentence_in_both_languages() {
        for kind in ["no-a", "port-80", "wrong-ip", "other"] {
            let code = acme_code(kind);
            let english = strings::say(Language::En, code, &[]);
            let turkish = strings::say(Language::Tr, code, &[]);
            assert_ne!(english, code);
            assert_ne!(turkish, code);
            assert_ne!(english, turkish);
        }
    }

    #[test]
    fn a_fake_dns_records_the_txt_and_sends_nothing() {
        let mut dns = MemoryDns::default();
        dns.upsert_txt(&TxtRecord {
            name: "_acme-challenge.xl.example.com".into(),
            content: "challenge".into(),
        })
        .expect("recorded");
        assert_eq!(dns.records.len(), 1);
        assert!(
            dns.upsert_txt(&TxtRecord {
                name: String::new(),
                content: "x".into(),
            })
            .is_err()
        );
    }

    struct FakeHttp {
        sent: RefCell<Vec<CloudflareCall>>,
        body: String,
    }

    impl Http for FakeHttp {
        fn send(&mut self, call: &CloudflareCall) -> Result<String, String> {
            self.sent.borrow_mut().push(call.clone());
            if self.body.is_empty() {
                Err(format!("refused {}", call.authorization))
            } else {
                Ok(self.body.clone())
            }
        }
    }

    #[test]
    fn cloudflare_goes_through_the_fake_and_a_refusal_hides_the_token() {
        let token = "secret-token";
        let record = TxtRecord {
            name: "_acme-challenge.xl.example.com".into(),
            content: "challenge".into(),
        };
        let mut dns = CloudflareDns::new(
            FakeHttp {
                sent: RefCell::new(Vec::new()),
                body: "{\"success\": true}".into(),
            },
            token,
            "abc123",
        );
        dns.upsert_txt(&record).expect("published");
        let sent = dns.http.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].method, "POST");
        assert_eq!(
            sent[0].url,
            "https://api.cloudflare.com/client/v4/zones/abc123/dns_records"
        );
        assert_eq!(sent[0].authorization, "Bearer secret-token");
        assert!(sent[0].body.contains("challenge"));
        drop(sent);

        let mut refused = CloudflareDns::new(
            FakeHttp {
                sent: RefCell::new(Vec::new()),
                body: String::new(),
            },
            token,
            "abc123",
        );
        let error = refused.upsert_txt(&record).expect_err("refused");
        assert!(!error.contains(token), "{error}");
        assert!(error.contains("[redacted]"), "{error}");
    }

    #[test]
    fn curl_is_asked_through_the_machine_and_not_started() {
        let system = FakeSystem {
            program_answer: Ok("{\"success\":true}".into()),
            ..FakeSystem::default()
        };
        let mut dns = CloudflareDns::new(CurlHttp::new(&system), "secret-token", "abc123");
        dns.upsert_txt(&TxtRecord {
            name: "_acme-challenge.erp.example".into(),
            content: "challenge".into(),
        })
        .expect("the fake machine answered");
        let runs = system.runs.borrow();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].0, "curl");
        assert!(
            runs[0]
                .1
                .iter()
                .any(|arg| arg == "https://api.cloudflare.com/client/v4/zones/abc123/dns_records")
        );
        assert!(
            runs[0]
                .1
                .iter()
                .any(|arg| arg == "Authorization: Bearer secret-token")
        );
    }

    #[test]
    fn a_proxy_snippet_points_at_the_side_port() {
        for kind in ["iis", "nginx", "apache"] {
            let snippet = proxy_snippet(kind).expect(kind);
            assert!(
                snippet.contains(&windows_native::OTHER_HTTP_PORT.to_string()),
                "{kind}: {snippet}"
            );
        }
        assert!(proxy_snippet("other").is_none());
        let text = caddyfile(
            &HttpsMode::BehindProxy {
                http_port: windows_native::OTHER_HTTP_PORT,
                https_port: windows_native::OTHER_HTTPS_PORT,
            },
            "xl.example.com",
            "admin@example.com",
            "server:3001",
        );
        assert!(text.contains("auto_https off"));
        assert!(text.contains(":8080"));
        assert!(!text.contains("xl.example.com {"));
    }
}
