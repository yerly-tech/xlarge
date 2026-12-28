//! The self-host stack the README promises, checked on Compose config output.
//!
//! This test renders `deploy/docker-compose.yml` with `docker compose config`
//! (or the standalone `docker-compose`), and never starts a container.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The rendered config, or None when this machine has no Compose.
fn rendered() -> Option<String> {
    let file = root().join("deploy/docker-compose.yml");
    let commands: &[(&str, &[&str])] =
        &[("docker-compose", &["-f"]), ("docker", &["compose", "-f"])];
    for (program, prefix) in commands {
        let probe = if *program == "docker-compose" {
            Command::new(program).arg("version").output()
        } else {
            Command::new(program).args(["compose", "version"]).output()
        };
        let Ok(probe) = probe else { continue };
        if !probe.status.success() {
            continue;
        }
        let mut args: Vec<String> = prefix.iter().map(|arg| (*arg).to_string()).collect();
        args.push(file.display().to_string());
        args.push("config".into());
        let output = Command::new(program)
            .args(&args)
            .env("XLARGE_DB_PASSWORD", "compose-contract-root")
            .env("XLARGE_PORT", "3001")
            .env("XLARGE_CLIENT_ADDRESS_HEADER", "X-Forwarded-For")
            .env("XLARGE_TRUSTED_PROXY", "127.0.0.1")
            .current_dir(root())
            .output()
            .ok()?;
        if output.status.success() {
            return Some(String::from_utf8_lossy(&output.stdout).into_owned());
        }
    }
    None
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    text.split(start)
        .nth(1)
        .and_then(|rest| rest.split(end).next())
        .unwrap_or("")
}

fn glob_matches(pattern: &str, path: &str) -> bool {
    let Some(first) = pattern.chars().next() else {
        return path.is_empty();
    };
    match first {
        '*' => {
            glob_matches(&pattern[1..], path)
                || path
                    .chars()
                    .next()
                    .is_some_and(|c| c != '/' && glob_matches(pattern, &path[c.len_utf8()..]))
        }
        '?' => path
            .chars()
            .next()
            .is_some_and(|c| c != '/' && glob_matches(&pattern[1..], &path[c.len_utf8()..])),
        _ => path.starts_with(first) && glob_matches(&pattern[1..], &path[first.len_utf8()..]),
    }
}

fn docker_pattern_matches(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim_matches('/');
    (0..=path.split('/').count()).any(|count| {
        let directory = path.split('/').take(count).collect::<Vec<_>>().join("/");
        if let Some(pattern) = pattern.strip_prefix("**/") {
            std::iter::successors(Some(directory.as_str()), |rest| {
                rest.split_once('/').map(|(_, suffix)| suffix)
            })
            .any(|candidate| glob_matches(pattern, candidate))
        } else {
            glob_matches(pattern, &directory)
        }
    })
}

fn dockerignore_excludes(ignore: &str, path: &str) -> bool {
    let mut excluded = false;
    for line in ignore.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (included, pattern) = line
            .strip_prefix('!')
            .map_or((false, line), |pattern| (true, pattern));
        if docker_pattern_matches(pattern, path) {
            excluded = !included;
        }
    }
    excluded
}

#[test]
fn the_self_host_stack_trusts_the_configured_proxy_for_caller_addresses() {
    let example = std::fs::read_to_string(root().join("deploy/.env.example")).expect("env example");
    for variable in ["XLARGE_CLIENT_ADDRESS_HEADER", "XLARGE_TRUSTED_PROXY"] {
        assert!(
            example
                .lines()
                .any(|line| line.trim() == format!("{variable}=")),
            "the example does not expose {variable}"
        );
    }

    let Some(config) = rendered() else {
        eprintln!("docker compose is not installed: the stack contract was not rendered here");
        return;
    };
    let server = between(&config, "  server:\n", "\nnetworks:\n");
    assert!(!server.is_empty(), "the server service is missing");
    assert!(
        server.contains("XLARGE_CLIENT_ADDRESS_HEADER: X-Forwarded-For"),
        "the caller header was not forwarded:\n{server}"
    );
    assert!(
        server.contains("XLARGE_TRUSTED_PROXY: 127.0.0.1"),
        "the trusted proxy was not forwarded:\n{server}"
    );
}

#[test]
fn the_image_accepts_connections_from_outside_even_with_an_older_compose_file() {
    let dockerfile = std::fs::read_to_string(root().join("deploy/Dockerfile")).expect("Dockerfile");
    let runtime = dockerfile.rsplit_once("\nFROM ").expect("runtime stage").1;
    assert!(
        runtime
            .replace("\\\n", " ")
            .lines()
            .filter_map(|line| line.strip_prefix("ENV "))
            .any(|vars| vars
                .split_whitespace()
                .any(|var| var == "XLARGE_LISTEN=0.0.0.0")),
        "the image itself must listen beyond loopback"
    );
}

#[test]
fn the_self_host_stack_has_no_root_login_open_http_or_environment_secrets() {
    let Some(config) = rendered() else {
        eprintln!("docker compose is not installed: the stack contract was not rendered here");
        return;
    };
    let database = between(&config, "  database:\n", "  server:\n");
    let server = between(&config, "  server:\n", "\nnetworks:\n");
    assert!(!database.is_empty(), "the database service is missing");
    assert!(!server.is_empty(), "the server service is missing");

    assert!(server.contains("XLARGE_LISTEN: 0.0.0.0"), "{server}");

    // S-01: the server is the namespace user, and the database imports that
    // user from a file at every start.
    assert!(
        server.contains("XLARGE_DB_USER: xlarge"),
        "the server still signs in as another user:\n{server}"
    );
    assert!(
        server.contains("XLARGE_DB_LEVEL: namespace"),
        "the server user is not namespace-scoped:\n{server}"
    );
    assert!(
        server.contains("XLARGE_DB_PASS_FILE: /run/secrets/db_password"),
        "the server password is not a file:\n{server}"
    );
    assert!(
        !server
            .lines()
            .any(|line| line.trim_start().starts_with("XLARGE_DB_PASS:")),
        "the server still gets the password in its environment:\n{server}"
    );
    assert!(
        database.contains("--import-file"),
        "the database does not import the namespace user:\n{database}"
    );
    assert!(
        database.contains("/run/secrets/namespace.surql"),
        "the database does not see the namespace SQL file:\n{database}"
    );
    assert!(
        database.contains("SURREAL_USER: root"),
        "the database lost the root user it needs to import the namespace user"
    );

    // S-05: the mail URL is a file, and the raw variable is not set.
    assert!(
        server.contains("XLARGE_SMTP_URL_FILE: /run/secrets/smtp_url"),
        "the mail URL is not a file:\n{server}"
    );
    assert!(
        !server
            .lines()
            .any(|line| line.trim_start().starts_with("XLARGE_SMTP_URL:")),
        "the mail URL is still in the environment:\n{server}"
    );

    // S-04: plain HTTP is on loopback only.
    assert!(
        server.contains("host_ip: 127.0.0.1"),
        "the plain HTTP port is not bound to loopback:\n{server}"
    );
    assert!(
        server.contains("target: 3001"),
        "the server does not publish its port:\n{server}"
    );
    assert!(
        !server.contains("0.0.0.0:3001"),
        "the plain HTTP port is published on every interface:\n{server}"
    );

    // S-15: the hardening the harbor installer writes.
    for (name, block) in [("database", database), ("server", server)] {
        assert!(
            block.contains("read_only: true"),
            "{name} has a writable root"
        );
        assert!(
            block.contains("no-new-privileges:true"),
            "{name} can gain privileges"
        );
        assert!(block.contains("cap_drop:"), "{name} keeps capabilities");
        assert!(block.contains("- ALL"), "{name} keeps every capability");
    }

    // S-02: the example carries no working password.
    let example = std::fs::read_to_string(root().join("deploy/.env.example")).expect("env example");
    assert!(
        example
            .lines()
            .any(|line| line.trim() == "XLARGE_DB_PASSWORD="),
        "the example still supplies a database password"
    );
    assert!(
        !example.contains("change-this"),
        "the example still carries the old placeholder password"
    );
}

#[test]
fn the_build_context_excludes_secrets_and_keys_at_every_depth() {
    // S-10: secrets and keys never enter git or the build context.
    let gitignore = std::fs::read_to_string(root().join(".gitignore")).expect(".gitignore");
    for entry in ["secrets/", "*.key"] {
        assert!(
            gitignore.contains(entry),
            ".gitignore does not cover {entry}"
        );
    }

    let dockerignore =
        std::fs::read_to_string(root().join(".dockerignore")).expect(".dockerignore");
    for path in [
        "secrets/db_password",
        "deploy/secrets/db_password",
        "src/harbor/secrets/namespace_password",
        "deploy/backups/2026-12-06.xlarge",
        "root.key",
    ] {
        assert!(
            dockerignore_excludes(&dockerignore, path),
            "the Docker build context includes {path}"
        );
    }
    for extension in [
        "pem",
        "key",
        "p8",
        "p12",
        "pfx",
        "jks",
        "keystore",
        "mobileprovision",
        "token",
        "secret",
        "crt",
        "der",
        "csr",
        "p7b",
        "cer",
        "ovpn",
        "asc",
    ] {
        let path = format!("deploy/certificates/private.{extension}");
        assert!(
            dockerignore_excludes(&dockerignore, &path),
            "the Docker build context includes {path}"
        );
    }
    for path in [
        "Cargo.toml",
        "src/harbor/src/install.rs",
        "deploy/Dockerfile",
        "deploy/docker-compose.yml",
    ] {
        assert!(
            !dockerignore_excludes(&dockerignore, path),
            "the Docker build context wrongly excludes {path}"
        );
    }
}

#[test]
fn the_harbor_installer_writes_the_same_namespaced_database_login() {
    let compose = std::fs::read_to_string(root().join("src/harbor/src/golden/compose.yml"))
        .expect("the installer compose");
    assert!(!compose.contains("XLARGE_DB_USER: root"), "{compose}");
    assert!(!compose.contains("XLARGE_DB_LEVEL: root"), "{compose}");
    assert!(compose.contains("XLARGE_DB_USER: xlarge"), "{compose}");
    assert!(compose.contains("XLARGE_DB_LEVEL: namespace"), "{compose}");
    assert!(
        compose.contains("XLARGE_DB_PASS_FILE: /run/secrets/namespace_password"),
        "{compose}"
    );
    assert!(compose.contains("--import-file"), "{compose}");
    assert!(
        compose.contains("/run/secrets/namespace.surql"),
        "{compose}"
    );
}

#[test]
fn the_pinned_database_starts_without_a_shell() {
    for path in [
        "deploy/docker-compose.yml",
        "src/harbor/src/golden/compose.yml",
    ] {
        let compose = std::fs::read_to_string(root().join(path)).expect("Compose stack");
        let database = between(&compose, "  database:\n", "  server:\n");
        assert!(!database.contains("/bin/sh"), "{path} requires a shell");
        assert!(
            database.contains("surrealkv:///home/nonroot/xlarge.db")
                || database.contains("surrealkv:///home/nonroot/xlarge-v4.db"),
            "{path} does not use the database home directly"
        );
    }
}

/// The hand-run stack runs SurrealDB 4 on a store of its own, so pointing the
/// existing volume at 4.1 never opens the store 3.3.5 wrote there.
#[test]
fn the_hand_run_stack_never_opens_the_3x_store_with_surrealdb_4() {
    let compose =
        std::fs::read_to_string(root().join("deploy/docker-compose.yml")).expect("Compose stack");
    let database = between(&compose, "  database:\n", "  server:\n");
    assert!(database.contains("surrealdb/surrealdb:v4."), "{database}");
    assert!(
        database.contains("- surrealkv:///home/nonroot/xlarge-v4.db"),
        "{database}"
    );
    assert!(
        !database.contains("- surrealkv:///home/nonroot/xlarge.db"),
        "{database}"
    );
    let guide = std::fs::read_to_string(root().join("deploy/README.md")).expect("guide");
    assert!(
        guide.contains("## Upgrading from SurrealDB 3.3.5"),
        "the guide gives the steps"
    );
}

#[test]
fn the_namespace_import_selects_the_product_namespace() {
    for path in [
        "deploy/README.md",
        "docs/self-host.md",
        "scripts/rehearse/self-host.sh",
        "src/harbor/src/install.rs",
        "src/harbor/src/native/setup.rs",
    ] {
        let source = std::fs::read_to_string(root().join(path)).expect("namespace import");
        assert!(
            source.contains("USE NS yerly;"),
            "{path} imports the namespace user without selecting a namespace"
        );
    }
}

#[test]
fn the_install_guides_keep_passwords_and_backups_from_other_local_users() {
    for path in ["deploy/README.md", "docs/self-host.md"] {
        let guide = std::fs::read_to_string(root().join(path)).expect("install guide");
        assert!(
            guide.contains("chmod 600 deploy/.env"),
            "{path} leaves the root database password readable"
        );
        assert!(
            guide.contains("chmod 700 deploy/secrets"),
            "{path} leaves the secret folder traversable"
        );
        for line in guide.lines().filter(|line| line.contains("surreal ")) {
            assert!(
                !line.contains("--pass"),
                "{path} puts a password in a process list: {line}"
            );
        }
    }

    let rehearsal = std::fs::read_to_string(root().join("scripts/rehearse/self-host.sh"))
        .expect("self-host rehearsal");
    assert!(
        rehearsal.contains("chmod 600 \"$WORK/.env\""),
        "the rehearsal does not follow the guide's .env mode"
    );
    let nightly = std::fs::read_to_string(root().join("deploy/server/backup.sh"))
        .expect("nightly backup script");
    assert!(nightly.contains("chmod 700 \"$dir\""));
    assert!(nightly.contains("chmod 600 \"$dir/.whole\""));
}

#[test]
fn ci_uses_only_actions_pinned_by_this_repository() {
    let dir = root().join(".github/workflows");
    for entry in std::fs::read_dir(&dir).expect("workflows") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("yml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("workflow");
        for line in text.lines() {
            let Some(rest) = line.trim_start().strip_prefix("- uses: ") else {
                continue;
            };
            assert!(
                rest.trim_start().starts_with("./"),
                "{} names a moving action: {}",
                path.display(),
                rest.trim()
            );
        }
    }
}

#[test]
fn the_image_bases_are_pinned_by_digest() {
    let dockerfile = std::fs::read_to_string(root().join("deploy/Dockerfile")).expect("Dockerfile");
    for line in dockerfile.lines() {
        if !line.starts_with("FROM ") {
            continue;
        }
        let Some((_, digest)) = line.split_once("@sha256:") else {
            panic!("image base is not pinned by digest: {line}");
        };
        let hex = digest.split_whitespace().next().unwrap_or("");
        assert_eq!(hex.len(), 64, "digest is not 64 hex characters: {line}");
        assert!(
            hex.chars().all(|c| c.is_ascii_hexdigit()),
            "digest is not hex: {line}"
        );
    }
}

/// Windows PowerShell 5.1 and pwsh 7 both run past a native program's
/// non-zero exit code even under `$ErrorActionPreference = 'Stop'`. The script
/// itself has to read `$LASTEXITCODE` after minisign and stop before the copy,
/// or a refused signature still places the binary.
#[test]
fn the_windows_installer_stops_when_minisign_refuses_the_signature() {
    let script = std::fs::read_to_string(root().join("deploy/get/xlarge.ps1"))
        .expect("the Windows get script");
    let verify = script
        .find("minisign -V")
        .expect("the script verifies with minisign");
    let copy = script
        .find("Copy-Item")
        .expect("the script places the binary with Copy-Item");
    assert!(verify < copy, "the signature is checked before the copy");
    let after_verify = &script[verify..copy];
    let check = after_verify
        .find("if ($LASTEXITCODE -ne 0)")
        .unwrap_or_else(|| {
            panic!("no exit-code check between minisign and the copy:\n{after_verify}")
        });
    assert!(
        after_verify[check..].contains("throw"),
        "a refused signature must throw before the copy:\n{after_verify}"
    );
}

/// The POSIX script stops on minisign's exit code through `set -e`, which has
/// to be on before the verify line.
#[test]
fn the_posix_installer_stops_when_minisign_refuses_the_signature() {
    let script =
        std::fs::read_to_string(root().join("deploy/get/xlarge")).expect("the POSIX get script");
    let strict = script
        .find("set -eu")
        .expect("the script runs with set -eu");
    let verify = script
        .find("minisign -V")
        .expect("the script verifies with minisign");
    let place = script
        .find("install -m")
        .expect("the script places the binary");
    assert!(strict < verify && verify < place, "{script}");
}
