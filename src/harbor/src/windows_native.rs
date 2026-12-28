//! Native on Windows: the Service Control Manager, the folders, the ACLs.
//!
//! Spec 182 names the `windows-service` crate for this. It is not linked:
//! adding a crate is a separate decision, and Linux already drives systemd
//! by running `systemctl` rather than by linking a library. Windows is driven
//! the same way, with `sc.exe`, `icacls.exe`, `reg.exe` and `certutil.exe`.
//! A test answers those programs. Nothing here opens a port or a service.
//!
//! The account is the virtual service account Windows creates for a service
//! (`NT SERVICE\<name>`). There is one per service, because that account's
//! name is the service's name. It is not a person and it has no password.

use std::path::Path;

/// Where the programs go. Spec 182.
pub const INSTALL_DIR: &str = r"C:\Program Files\Yerly XL";

/// Where the database and the server's files go. Spec 182.
pub const DATA_DIR: &str = r"C:\ProgramData\Yerly XL";

/// Firewall profiles when nobody has picked. Public is left out: an install
/// on a laptop should not open 80 and 443 on a café network.
pub const DEFAULT_FIREWALL_PROFILES: &str = "Domain,Private";

/// The HTTP port offered when 80 is taken.
pub const OTHER_HTTP_PORT: u16 = 8080;

/// The HTTPS port offered when 443 is taken.
pub const OTHER_HTTPS_PORT: u16 = 8443;

/// One program a fake host is asked to run, arguments already split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// `sc.exe`, `icacls.exe`, `reg.exe` or `certutil.exe`.
    pub program: &'static str,
    /// The argument vector. A path with a space is one argument.
    pub args: Vec<String>,
}

/// The three services, in start order. Stop goes the other way.
pub const SERVICES: &[(&str, &str)] = &[
    ("xlarge-database", "Yerly XL database"),
    ("xlarge-server", "Yerly XL server"),
    ("xlarge-caddy", "Yerly XL Caddy"),
];

/// `NT SERVICE\xlarge-database` and the same for the other two.
pub fn service_account(service: &str) -> String {
    format!(r"NT SERVICE\{service}")
}

/// A path under `base`. A Windows base keeps backslashes, so a test on
/// another operating system still sees `C:\Program Files\...`. A base this
/// process created (a temporary folder) is joined with the local separator,
/// so the bytes can actually be written there.
pub fn path_in(base: &Path, parts: &[&str]) -> String {
    let text = base.display().to_string();
    if text.contains('\\') {
        let mut out = text;
        for part in parts {
            out.push('\\');
            out.push_str(part);
        }
        out
    } else {
        let mut path = base.to_path_buf();
        for part in parts {
            path.push(part);
        }
        path.display().to_string()
    }
}

/// `sc.exe create` for the three services. The database listens on
/// `127.0.0.1` only. `start= auto` is what brings them back after a reboot.
/// `obj=` is the virtual service account. `password=` is empty because that
/// account has none.
pub fn create_steps(install: &Path, data: &Path) -> Vec<Step> {
    SERVICES
        .iter()
        .map(|(name, display)| Step {
            program: "sc.exe",
            args: vec![
                "create".into(),
                (*name).into(),
                "binPath=".into(),
                bin_path(install, data, name),
                "start=".into(),
                "auto".into(),
                "obj=".into(),
                service_account(name),
                "password=".into(),
                String::new(),
                "DisplayName=".into(),
                (*display).into(),
            ],
        })
        .collect()
}

/// Restart three times, five seconds apart, and try again the next day.
/// `sc.exe failure` is the Service Control Manager's restart-on-failure.
pub fn failure_steps() -> Vec<Step> {
    SERVICES
        .iter()
        .map(|(name, _)| Step {
            program: "sc.exe",
            args: vec![
                "failure".into(),
                (*name).into(),
                "reset=".into(),
                "86400".into(),
                "actions=".into(),
                "restart/5000/restart/5000/restart/5000".into(),
            ],
        })
        .collect()
}

/// `sc.exe start` for each service, database first.
pub fn start_steps() -> Vec<Step> {
    control_steps("start", false)
}

/// `sc.exe stop` for each service, Caddy first.
pub fn stop_steps() -> Vec<Step> {
    control_steps("stop", true)
}

/// `sc.exe delete` for each service, Caddy first.
pub fn delete_steps() -> Vec<Step> {
    control_steps("delete", true)
}

/// `sc.exe query`, whose answer carries `RUNNING` or `STOPPED`.
pub fn query_step(service: &str) -> Step {
    Step {
        program: "sc.exe",
        args: vec!["query".into(), service.into()],
    }
}

fn control_steps(verb: &'static str, reverse: bool) -> Vec<Step> {
    let mut names: Vec<&str> = SERVICES.iter().map(|(name, _)| *name).collect();
    if reverse {
        names.reverse();
    }
    names
        .into_iter()
        .map(|name| Step {
            program: "sc.exe",
            args: vec![verb.into(), name.into()],
        })
        .collect()
}

/// The environment the server service needs. The password stays in the file
/// the Linux unit already points at; it is not copied into the command line.
pub fn server_environment(install: &Path, data: &Path, domain: &str) -> Vec<(String, String)> {
    vec![
        ("XLARGE_LISTEN".into(), "127.0.0.1".into()),
        ("XLARGE_DB".into(), "ws://127.0.0.1:8000".into()),
        ("XLARGE_NS".into(), "yerly".into()),
        ("XLARGE_DB_USER".into(), "xlarge".into()),
        (
            "XLARGE_DB_PASS_FILE".into(),
            path_in(install, &["secrets", "namespace_password"]),
        ),
        ("XLARGE_DB_LEVEL".into(), "namespace".into()),
        ("XLARGE_FILES".into(), path_in(data, &["files"])),
        ("XLARGE_TENANT".into(), "acme".into()),
        ("XLARGE_PUBLIC_URL".into(), format!("https://{domain}")),
        (
            "XLARGE_CLIENT_ADDRESS_HEADER".into(),
            "X-Forwarded-For".into(),
        ),
        ("XLARGE_TRUSTED_PROXY".into(), "127.0.0.1".into()),
        ("XLARGE_CLOUD_MODELS".into(), "closed".into()),
        ("RUST_LOG".into(), "info".into()),
    ]
}

/// `reg.exe add` of a service's environment. `REG_MULTI_SZ` separates values
/// with `\0`, which is what the Service Control Manager reads.
pub fn environment_step(service: &str, pairs: &[(String, String)]) -> Step {
    let data = pairs
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(r"\0");
    Step {
        program: "reg.exe",
        args: vec![
            "add".into(),
            format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{service}"),
            "/f".into(),
            "/v".into(),
            "Environment".into(),
            "/t".into(),
            "REG_MULTI_SZ".into(),
            "/d".into(),
            data,
        ],
    }
}

/// ACLs. The database account can write the database and read the secrets.
/// The server account can write the files and read the secrets. Caddy can
/// write its own folder and run the programs. Caddy is not granted the
/// secrets. Administrators and SYSTEM keep full control so the machine can
/// still be managed after inheritance is removed.
pub fn acl_steps(install: &Path, data: &Path) -> Vec<Step> {
    let database = service_account("xlarge-database");
    let server = service_account("xlarge-server");
    let caddy = service_account("xlarge-caddy");
    vec![
        grant(
            &path_in(install, &["bin"]),
            &[
                (&database, "(OI)(CI)RX"),
                (&server, "(OI)(CI)RX"),
                (&caddy, "(OI)(CI)RX"),
            ],
        ),
        grant(&path_in(install, &["Caddyfile"]), &[(&caddy, "R")]),
        grant(
            &path_in(install, &["secrets"]),
            &[(&database, "(OI)(CI)R"), (&server, "(OI)(CI)R")],
        ),
        grant(&path_in(data, &["database"]), &[(&database, "(OI)(CI)M")]),
        grant(&path_in(data, &["files"]), &[(&server, "(OI)(CI)M")]),
        grant(&path_in(data, &["caddy"]), &[(&caddy, "(OI)(CI)M")]),
    ]
}

fn grant(path: &str, aces: &[(&str, &str)]) -> Step {
    let mut args = vec![path.to_string(), "/inheritance:r".into()];
    for (account, rights) in aces {
        args.push("/grant:r".into());
        args.push(format!("{account}:{rights}"));
    }
    args.push("/grant:r".into());
    args.push(r"NT AUTHORITY\SYSTEM:(OI)(CI)F".into());
    args.push("/grant:r".into());
    args.push(r"BUILTIN\Administrators:(OI)(CI)F".into());
    Step {
        program: "icacls.exe",
        args,
    }
}

/// The firewall, as a script a person can read. Only 80 and 443, only the
/// profiles named here. Nothing in this function runs it.
pub fn firewall_script(profiles: &str) -> Result<String, String> {
    if !profiles_ok(profiles) {
        return Err(
            "the profiles are a list such as Domain,Private, with no other characters".into(),
        );
    }
    let mut lines = Vec::new();
    for (port, name) in [(80, "HTTP"), (443, "HTTPS")] {
        lines.push(format!(
            "New-NetFirewallRule -DisplayName 'Yerly XL {name}' -Direction Inbound -Protocol TCP -LocalPort {port} -Action Allow -Profile {profiles}"
        ));
    }
    Ok(lines.join("\n") + "\n")
}

fn profiles_ok(profiles: &str) -> bool {
    !profiles.is_empty()
        && profiles
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || char == ',')
}

/// `certutil -addstore Root`, the trust-store command spec 182 names.
pub fn certutil_args(cert: &Path) -> Vec<String> {
    vec![
        "-addstore".into(),
        "Root".into(),
        cert.display().to_string(),
    ]
}

/// Who is listening, for the port check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebPort {
    /// 80 or 443. Any other port is ignored.
    pub port: u16,
    /// The process name, such as `w3wp.exe`.
    pub process: String,
}

/// What to do when 80 or 443 is taken: another pair of ports, and the
/// reverse-proxy snippet for the program that holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortChoice {
    /// The process the choice was made from. Port 443 wins over port 80.
    pub process: String,
    /// `iis`, `nginx`, `apache` or `other`.
    pub kind: &'static str,
    /// The snippet, or a sentence when the program is not one of the three.
    pub snippet: String,
}

/// IIS, nginx or Apache on 80 or 443. Nothing, when those ports are free.
pub fn reverse_proxy(holders: &[WebPort]) -> Option<PortChoice> {
    let relevant: Vec<&WebPort> = holders
        .iter()
        .filter(|holder| holder.port == 80 || holder.port == 443)
        .collect();
    let chosen = relevant
        .iter()
        .find(|holder| holder.port == 443)
        .or_else(|| relevant.first())?;
    let kind = proxy_kind(&chosen.process);
    let snippet = match kind {
        "iis" => iis_snippet(),
        "nginx" => nginx_snippet(),
        "apache" => apache_snippet(),
        _ => format!(
            "{} is listening. Yerly XL can use {OTHER_HTTP_PORT} and {OTHER_HTTPS_PORT} instead. No reverse-proxy snippet is built for this program.",
            chosen.process
        ),
    };
    Some(PortChoice {
        process: chosen.process.clone(),
        kind,
        snippet,
    })
}

/// The sentence the port check shows, snippet included.
pub fn ports_advice(holders: &[WebPort]) -> Option<String> {
    let choice = reverse_proxy(holders)?;
    let ports = holders
        .iter()
        .filter(|holder| holder.port == 80 || holder.port == 443)
        .map(|holder| format!("{} ({})", holder.port, holder.process))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "in use: {ports}. Put Yerly XL on {OTHER_HTTP_PORT}/{OTHER_HTTPS_PORT}, or proxy to 127.0.0.1:{OTHER_HTTP_PORT} with this {} snippet:\n{}",
        choice.kind, choice.snippet
    ))
}

/// Replace the port check's detail when something is holding 80 or 443 and
/// the machine could name it. The level stays a failure: the default ports
/// are not free. The detail is the way through.
pub fn annotate_ports(report: &mut crate::check::CheckReport, holders: &[WebPort]) {
    let Some(advice) = ports_advice(holders) else {
        return;
    };
    if let Some(found) = report
        .checks
        .iter_mut()
        .find(|item| item.id == crate::check::id::PORTS)
    {
        found.detail = advice;
        found.level = crate::check::Level::Fail;
    }
}

fn proxy_kind(process: &str) -> &'static str {
    let name = process.rsplit(['\\', '/']).next().unwrap_or(process);
    let lower = name.to_ascii_lowercase();
    if lower.contains("w3wp")
        || lower.contains("iisexpress")
        || lower.contains("w3svc")
        || lower.contains("world wide web publishing")
    {
        "iis"
    } else if lower.contains("nginx") {
        "nginx"
    } else if lower == "httpd" || lower == "httpd.exe" || lower.contains("apache") {
        "apache"
    } else {
        "other"
    }
}

fn iis_snippet() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<configuration>
  <system.webServer>
    <rewrite>
      <rules>
        <rule name="Yerly XL" stopProcessing="true">
          <match url="(.*)" />
          <action type="Rewrite" url="http://127.0.0.1:{OTHER_HTTP_PORT}/{{R:1}}" />
        </rule>
      </rules>
    </rewrite>
  </system.webServer>
</configuration>
"#
    )
}

fn nginx_snippet() -> String {
    format!(
        r#"location / {{
    proxy_pass http://127.0.0.1:{OTHER_HTTP_PORT};
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
}}
"#
    )
}

fn apache_snippet() -> String {
    format!(
        r#"ProxyPreserveHost On
ProxyPass / http://127.0.0.1:{OTHER_HTTP_PORT}/
ProxyPassReverse / http://127.0.0.1:{OTHER_HTTP_PORT}/
"#
    )
}

fn bin_path(install: &Path, data: &Path, service: &str) -> String {
    match service {
        "xlarge-database" => {
            let program = quote(&path_in(install, &["bin", "surreal"]));
            let store = quote(&format!("surrealkv://{}", path_in(data, &["database"])));
            let import = quote(&path_in(install, &["secrets", "namespace.surql"]));
            format!("{program} start --bind 127.0.0.1:8000 --import-file {import} {store}")
        }
        "xlarge-server" => {
            let program = quote(&path_in(install, &["bin", "xlarge-server"]));
            format!("{program} serve")
        }
        "xlarge-caddy" => {
            let program = quote(&path_in(install, &["bin", "caddy"]));
            let config = quote(&path_in(install, &["Caddyfile"]));
            format!("{program} run --config {config} --adapter caddyfile")
        }
        _ => String::new(),
    }
}

fn quote(text: &str) -> String {
    if text.contains(' ') || text.contains('\t') {
        format!("\"{text}\"")
    } else {
        text.to_string()
    }
}

/// The last lines of one service, from the Application log.
pub fn log_step(service: &str, lines: usize) -> Step {
    Step {
        program: "wevtutil.exe",
        args: vec![
            "qe".into(),
            "Application".into(),
            "/q".into(),
            format!("*[System[Provider[@Name='{service}']]]"),
            "/c".into(),
            lines.to_string(),
            "/rd:true".into(),
            "/f:text".into(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn windows_install() -> std::path::PathBuf {
        Path::new(INSTALL_DIR).to_path_buf()
    }

    fn windows_data() -> std::path::PathBuf {
        Path::new(DATA_DIR).to_path_buf()
    }

    #[test]
    fn the_folders_are_the_ones_spec_182_names() {
        assert_eq!(INSTALL_DIR, r"C:\Program Files\Yerly XL");
        assert_eq!(DATA_DIR, r"C:\ProgramData\Yerly XL");
    }

    #[test]
    fn services_bind_the_database_to_localhost_and_restart_on_failure() {
        let created = create_steps(&windows_install(), &windows_data());
        assert_eq!(created.len(), 3);
        let database = &created[0];
        assert_eq!(database.program, "sc.exe");
        assert_eq!(database.args[0], "create");
        assert_eq!(database.args[1], "xlarge-database");
        let bin = database
            .args
            .iter()
            .find(|arg| arg.contains("surreal"))
            .expect("binPath");
        assert!(bin.contains("127.0.0.1:8000"), "{bin}");
        assert!(!bin.contains("0.0.0.0"), "{bin}");
        assert!(
            bin.contains(r"C:\Program Files\Yerly XL\bin\surreal"),
            "{bin}"
        );
        assert!(
            bin.contains(r"surrealkv://C:\ProgramData\Yerly XL\database"),
            "{bin}"
        );
        assert!(
            database
                .args
                .iter()
                .any(|arg| arg == r"NT SERVICE\xlarge-database")
        );
        assert!(database.args.iter().any(|arg| arg == "auto"));
        let failure = &failure_steps()[0];
        assert!(
            failure
                .args
                .iter()
                .any(|arg| arg == "restart/5000/restart/5000/restart/5000")
        );
    }

    #[test]
    fn the_server_environment_points_at_the_password_file() {
        let pairs = server_environment(&windows_install(), &windows_data(), "xl.example.com");
        let pass = pairs
            .iter()
            .find(|(key, _)| key == "XLARGE_DB_PASS_FILE")
            .expect("pass file");
        assert_eq!(
            pass.1,
            r"C:\Program Files\Yerly XL\secrets\namespace_password"
        );
        let url = pairs
            .iter()
            .find(|(key, _)| key == "XLARGE_PUBLIC_URL")
            .expect("url");
        assert_eq!(url.1, "https://xl.example.com");
        let step = environment_step("xlarge-server", &pairs);
        assert_eq!(step.program, "reg.exe");
        assert!(step.args.iter().any(|arg| arg == "REG_MULTI_SZ"));
        assert!(
            step.args
                .iter()
                .any(|arg| arg.contains("XLARGE_DB=ws://127.0.0.1:8000"))
        );
    }

    #[test]
    fn the_windows_server_trusts_only_the_local_proxy_for_caller_addresses() {
        let pairs = server_environment(&windows_install(), &windows_data(), "xl.example.com");
        for pair in [
            ("XLARGE_CLIENT_ADDRESS_HEADER", "X-Forwarded-For"),
            ("XLARGE_TRUSTED_PROXY", "127.0.0.1"),
        ] {
            assert!(
                pairs.contains(&(pair.0.into(), pair.1.into())),
                "missing {pair:?}"
            );
        }
    }

    #[test]
    fn caddy_is_not_granted_the_secrets() {
        let steps = acl_steps(&windows_install(), &windows_data());
        let secrets = steps
            .iter()
            .find(|step| step.args[0].ends_with("secrets"))
            .expect("secrets");
        let text = secrets.args.join(" ");
        assert!(
            text.contains(r"NT SERVICE\xlarge-database:(OI)(CI)R"),
            "{text}"
        );
        assert!(
            text.contains(r"NT SERVICE\xlarge-server:(OI)(CI)R"),
            "{text}"
        );
        assert!(
            !text.contains("xlarge-caddy"),
            "caddy can read the database password: {text}"
        );
        let database = steps
            .iter()
            .find(|step| step.args[0].ends_with("database"))
            .expect("database");
        assert!(
            database
                .args
                .join(" ")
                .contains(r"NT SERVICE\xlarge-database:(OI)(CI)M")
        );
        assert_eq!(secrets.program, "icacls.exe");
    }

    #[test]
    fn the_firewall_plan_is_two_rules_and_nothing_else() {
        let script = firewall_script(DEFAULT_FIREWALL_PROFILES).expect("profiles");
        assert!(script.contains("New-NetFirewallRule"));
        assert!(script.contains("-LocalPort 80"));
        assert!(script.contains("-LocalPort 443"));
        assert!(script.contains("-Profile Domain,Private"));
        assert!(!script.contains("-LocalPort 22"), "{script}");
        assert!(firewall_script("Domain;Remove-Item").is_err());
        assert!(firewall_script("").is_err());
    }

    #[test]
    fn certutil_adds_the_root_the_way_spec_182_names() {
        let args = certutil_args(Path::new(r"C:\ProgramData\Yerly XL\caddy\root.crt"));
        assert_eq!(
            args,
            vec![
                "-addstore".to_string(),
                "Root".to_string(),
                r"C:\ProgramData\Yerly XL\caddy\root.crt".to_string(),
            ]
        );
    }

    #[test]
    fn iis_on_443_offers_another_port_and_a_rewrite_rule() {
        let holders = vec![
            WebPort {
                port: 80,
                process: "w3wp.exe".into(),
            },
            WebPort {
                port: 443,
                process: r"C:\Windows\System32\w3wp.exe".into(),
            },
        ];
        let choice = reverse_proxy(&holders).expect("iis");
        assert_eq!(choice.kind, "iis");
        assert!(choice.snippet.contains("system.webServer"));
        assert!(choice.snippet.contains("http://127.0.0.1:8080/"));
        let advice = ports_advice(&holders).expect("advice");
        assert!(advice.contains("w3wp.exe"));
        assert!(advice.contains("8080/8443"));
        let nginx = reverse_proxy(&[WebPort {
            port: 80,
            process: "nginx.exe".into(),
        }])
        .expect("nginx");
        assert_eq!(nginx.kind, "nginx");
        assert!(nginx.snippet.contains("proxy_pass http://127.0.0.1:8080"));
        let apache = reverse_proxy(&[WebPort {
            port: 443,
            process: "httpd.exe".into(),
        }])
        .expect("apache");
        assert_eq!(apache.kind, "apache");
        assert!(
            apache
                .snippet
                .contains("ProxyPass / http://127.0.0.1:8080/")
        );
        assert!(
            reverse_proxy(&[WebPort {
                port: 3001,
                process: "w3wp.exe".into(),
            }])
            .is_none()
        );
    }
}
