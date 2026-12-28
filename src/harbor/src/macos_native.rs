//! Native on macOS: launchd daemons and the trust store.
//!
//! Spec 182. The account is `xlarge`, created with `dscl` (a uid below 500,
//! group `staff`, so no new group). The daemons are launchd plists. A test
//! answers `dscl`, `launchctl` and `security`. Nothing here opens a port.
//!
//! A plist keeps each program argument in its own `<string>`, because the
//! data folder (`/Library/Application Support/yerly-xl`) contains a space and
//! launchd must not split it.

use std::path::Path;

/// Where the programs go. Spec 182.
pub const INSTALL_DIR: &str = "/usr/local/yerly-xl";

/// Where the database and the server's files go. Spec 182.
pub const DATA_DIR: &str = "/Library/Application Support/yerly-xl";

/// Where launchd reads system daemons.
pub const DAEMON_DIR: &str = "/Library/LaunchDaemons";

/// The system keychain `security add-trusted-cert` writes into.
pub const SYSTEM_KEYCHAIN: &str = "/Library/Keychains/System.keychain";

/// Below 500, and not a uid macOS already uses for a system account.
pub const SERVICE_UID: &str = "353";

/// `staff`. The account joins it instead of growing a group of its own.
pub const STAFF_GID: &str = "20";

/// The three daemons, in start order. Stop goes the other way.
///
/// The label is what `launchctl` addresses as `system/<label>`. The stem is
/// the log file under the data folder.
pub const SERVICES: &[(&str, &str, &str)] = &[
    ("xlarge-database", "tech.yerly.xlarge.database", "database"),
    ("xlarge-server", "tech.yerly.xlarge.server", "server"),
    ("xlarge-caddy", "tech.yerly.xlarge.caddy", "caddy"),
];

/// The macOS account's record and home: `/Users/` and the service account's
/// name. Spec 182.
pub fn account_path() -> String {
    format!("/Users/{}", crate::native::SERVICE_USER)
}

/// `dscl . -create` for the service account. The bare create is first, so a
/// second install sees the user and does not repeat these.
pub fn account_steps(home: &str) -> Vec<Vec<String>> {
    let user = account_path();
    vec![
        vec![".".into(), "-create".into(), user.clone()],
        vec![
            ".".into(),
            "-create".into(),
            user.clone(),
            "UserShell".into(),
            "/usr/bin/false".into(),
        ],
        vec![
            ".".into(),
            "-create".into(),
            user.clone(),
            "NFSHomeDirectory".into(),
            home.into(),
        ],
        vec![
            ".".into(),
            "-create".into(),
            user.clone(),
            "UniqueID".into(),
            SERVICE_UID.into(),
        ],
        vec![
            ".".into(),
            "-create".into(),
            user,
            "PrimaryGroupID".into(),
            STAFF_GID.into(),
        ],
    ]
}

/// The three plists. `db_password` is the database's own secret. The server
/// plist points at the password file and does not copy the secret.
pub fn service_plists(
    install: &Path,
    data: &Path,
    domain: &str,
    db_password: &str,
) -> Result<Vec<(String, String)>, String> {
    let install = flat(install)?;
    let data = flat(data)?;
    let mut written = Vec::new();
    for (unit, label, stem) in SERVICES {
        let args = program_args(&install, &data, unit)?;
        let env = environment(unit, &install, &data, domain, db_password);
        let log = format!("{data}/logs/{stem}.log");
        let body = plist(label, &args, &env, &log);
        written.push((format!("{label}.plist"), body));
    }
    Ok(written)
}

/// `security add-trusted-cert`, the trust-store command spec 182 names.
pub fn trust_args(cert: &Path) -> Vec<String> {
    vec![
        "add-trusted-cert".into(),
        "-d".into(),
        "-r".into(),
        "trustRoot".into(),
        "-k".into(),
        SYSTEM_KEYCHAIN.into(),
        cert.display().to_string(),
    ]
}

/// `system/tech.yerly.xlarge.database` and the same for the other two.
pub fn target(label: &str) -> String {
    format!("system/{label}")
}

fn program_args(install: &str, data: &str, unit: &str) -> Result<Vec<String>, String> {
    let bin = |name: &str| flat_text(&format!("{install}/bin/{name}"));
    match unit {
        "xlarge-database" => Ok(vec![
            bin("surreal")?,
            "start".into(),
            "--bind".into(),
            "127.0.0.1:8000".into(),
            "--import-file".into(),
            flat_text(&format!("{install}/secrets/namespace.surql"))?,
            flat_text(&format!("surrealkv://{data}/database"))?,
        ]),
        "xlarge-server" => Ok(vec![bin("xlarge-server")?, "serve".into()]),
        "xlarge-caddy" => Ok(vec![
            bin("caddy")?,
            "run".into(),
            "--config".into(),
            flat_text(&format!("{install}/Caddyfile"))?,
            "--adapter".into(),
            "caddyfile".into(),
        ]),
        other => Err(format!("no daemon is named {other}")),
    }
}

fn environment(
    unit: &str,
    install: &str,
    data: &str,
    domain: &str,
    db_password: &str,
) -> Vec<(String, String)> {
    match unit {
        "xlarge-database" => vec![
            ("SURREAL_USER".into(), "root".into()),
            ("SURREAL_PASS".into(), db_password.into()),
        ],
        "xlarge-server" => vec![
            ("XLARGE_LISTEN".into(), "127.0.0.1".into()),
            ("XLARGE_DB".into(), "ws://127.0.0.1:8000".into()),
            ("XLARGE_NS".into(), "yerly".into()),
            ("XLARGE_DB_USER".into(), "xlarge".into()),
            (
                "XLARGE_DB_PASS_FILE".into(),
                format!("{install}/secrets/namespace_password"),
            ),
            ("XLARGE_DB_LEVEL".into(), "namespace".into()),
            ("XLARGE_FILES".into(), format!("{data}/files")),
            ("XLARGE_TENANT".into(), "acme".into()),
            ("XLARGE_PUBLIC_URL".into(), format!("https://{domain}")),
            (
                "XLARGE_CLIENT_ADDRESS_HEADER".into(),
                "X-Forwarded-For".into(),
            ),
            ("XLARGE_TRUSTED_PROXY".into(), "127.0.0.1".into()),
            ("XLARGE_CLOUD_MODELS".into(), "closed".into()),
            ("RUST_LOG".into(), "info".into()),
        ],
        _ => Vec::new(),
    }
}

/// `KeepAlive` is launchd's restart. `ThrottleInterval` is five seconds, the
/// same pause the Linux unit uses, so a crash does not spin.
fn plist(label: &str, args: &[String], env: &[(String, String)], log: &str) -> String {
    let mut body = String::new();
    body.push_str(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
"#,
    );
    body.push_str(&dict_string("Label", label));
    body.push_str(&dict_string("UserName", "xlarge"));
    body.push_str("  <key>RunAtLoad</key>\n  <true/>\n");
    body.push_str("  <key>KeepAlive</key>\n  <true/>\n");
    body.push_str("  <key>ThrottleInterval</key>\n  <integer>5</integer>\n");
    body.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for arg in args {
        body.push_str(&format!("    <string>{}</string>\n", xml_escape(arg)));
    }
    body.push_str("  </array>\n");
    body.push_str(&dict_string("StandardOutPath", log));
    body.push_str(&dict_string("StandardErrorPath", log));
    if !env.is_empty() {
        body.push_str("  <key>EnvironmentVariables</key>\n  <dict>\n");
        for (key, value) in env {
            body.push_str(&format!(
                "    <key>{}</key>\n    <string>{}</string>\n",
                xml_escape(key),
                xml_escape(value)
            ));
        }
        body.push_str("  </dict>\n");
    }
    body.push_str("</dict>\n</plist>\n");
    body
}

fn dict_string(key: &str, value: &str) -> String {
    format!(
        "  <key>{}</key>\n  <string>{}</string>\n",
        xml_escape(key),
        xml_escape(value)
    )
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn flat(path: &Path) -> Result<String, String> {
    flat_text(&path.display().to_string())
}

fn flat_text(text: &str) -> Result<String, String> {
    if text.is_empty() || text.chars().any(|char| matches!(char, '\n' | '\r' | '\0')) {
        return Err(format!("{text} cannot be an argument"));
    }
    Ok(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn the_folders_are_the_ones_spec_182_names() {
        assert_eq!(INSTALL_DIR, "/usr/local/yerly-xl");
        assert_eq!(DATA_DIR, "/Library/Application Support/yerly-xl");
        assert_eq!(DAEMON_DIR, "/Library/LaunchDaemons");
        assert!(DATA_DIR.contains(' '));
    }

    #[test]
    fn the_account_is_a_system_uid_in_staff_with_no_shell() {
        let steps = account_steps(DATA_DIR);
        assert_eq!(
            steps[0],
            vec![".".to_string(), "-create".to_string(), account_path()]
        );
        let text = steps
            .iter()
            .map(|args| args.join(" "))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("UserShell /usr/bin/false"), "{text}");
        assert!(
            text.contains("NFSHomeDirectory /Library/Application Support/yerly-xl"),
            "{text}"
        );
        assert!(text.contains("UniqueID 353"), "{text}");
        assert!(text.contains("PrimaryGroupID 20"), "{text}");
    }

    #[test]
    fn a_plist_keeps_the_spaced_path_as_one_argument_and_restarts() {
        let written = service_plists(
            Path::new(INSTALL_DIR),
            Path::new(DATA_DIR),
            "xl.example.com",
            "db-secret",
        )
        .expect("plists");
        assert_eq!(written.len(), 3);
        let database = &written[0].1;
        let store = format!("surrealkv://{DATA_DIR}/database");
        assert!(
            database.contains(&format!("<string>{store}</string>")),
            "the store path was split:\n{database}"
        );
        assert!(database.contains("<string>127.0.0.1:8000</string>"));
        assert!(!database.contains("0.0.0.0"));
        assert!(database.contains("<key>KeepAlive</key>"));
        assert!(database.contains("<key>UserName</key>\n  <string>xlarge</string>"));
        assert!(database.contains("<integer>5</integer>"));
        assert!(database.contains("StandardOutPath"));
        assert!(database.contains(&format!("{DATA_DIR}/logs/database.log")));
        let arguments = database
            .split("<key>EnvironmentVariables</key>")
            .next()
            .expect("arguments");
        assert!(
            !arguments.contains("db-secret"),
            "the database password is on the command line"
        );
        assert!(database.contains("<string>db-secret</string>"));
        let server = &written[1].1;
        assert!(!server.contains("db-secret"), "{server}");
        assert!(server.contains("XLARGE_DB_PASS_FILE"));
        assert!(server.contains(&format!("{INSTALL_DIR}/secrets/namespace_password")));
        assert!(server.contains("https://xl.example.com"));
        assert!(server.contains("<string>serve</string>"));
    }

    #[test]
    fn the_macos_server_trusts_only_the_local_proxy_for_caller_addresses() {
        let environment = environment(
            "xlarge-server",
            INSTALL_DIR,
            DATA_DIR,
            "xl.example.com",
            "p",
        );
        for pair in [
            ("XLARGE_CLIENT_ADDRESS_HEADER", "X-Forwarded-For"),
            ("XLARGE_TRUSTED_PROXY", "127.0.0.1"),
        ] {
            assert!(
                environment.contains(&(pair.0.into(), pair.1.into())),
                "missing {pair:?}"
            );
        }
    }

    #[test]
    fn a_domain_character_is_escaped_in_the_plist() {
        let written = service_plists(Path::new(INSTALL_DIR), Path::new(DATA_DIR), "a&b<c>", "p")
            .expect("plists");
        let server = &written[1].1;
        assert!(server.contains("https://a&amp;b&lt;c&gt;"), "{server}");
        assert!(!server.contains("https://a&b<c>"));
    }

    #[test]
    fn security_adds_the_root_the_way_spec_182_names() {
        let cert = Path::new("/Library/Application Support/yerly-xl/caddy/root.crt");
        assert_eq!(
            trust_args(cert),
            vec![
                "add-trusted-cert".to_string(),
                "-d".to_string(),
                "-r".to_string(),
                "trustRoot".to_string(),
                "-k".to_string(),
                SYSTEM_KEYCHAIN.to_string(),
                cert.display().to_string(),
            ]
        );
    }
}
