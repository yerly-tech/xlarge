//! Free helpers: the signed release, checked downloads, files on disk, and the
//! unit and Caddyfile texts.

use super::*;

pub(super) fn read_signed(
    env: &Env,
    system: &dyn System,
) -> Result<(ReleaseManifest, String), Error> {
    update::read_signed(
        &ReleaseSource::File(env.update_manifest.clone()),
        &env.release_keys,
        system,
    )
}

pub(super) fn ordered(pins: &[BinaryPin]) -> Result<Vec<&BinaryPin>, Error> {
    let mut out = Vec::new();
    for (role, file_name) in UNITS.iter().map(|(_, service, file)| (*service, *file)) {
        // The role is the service name: database, server, caddy.
        let pin = pins
            .iter()
            .find(|pin| pin.role == role)
            .ok_or_else(|| Error::Plan(format!("the release has no {role} binary")))?;
        if pin.file_name != file_name {
            return Err(Error::Plan(format!(
                "{role} is installed as {file_name}, not {}",
                pin.file_name
            )));
        }
        out.push(pin);
    }
    if pins.len() != UNITS.len() {
        return Err(Error::Plan("a native release has three binaries".into()));
    }
    Ok(out)
}

pub(super) fn fetch_all(fetch: &dyn Fetch, pins: &[&BinaryPin]) -> Result<Vec<Vec<u8>>, Error> {
    let mut out = Vec::new();
    for pin in pins {
        out.push(fetch_checked(fetch, pin)?);
    }
    Ok(out)
}

fn fetch_checked(fetch: &dyn Fetch, pin: &BinaryPin) -> Result<Vec<u8>, Error> {
    if pin.sha256.len() != 64 || !pin.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Plan(format!(
            "{} has no checksum pin",
            pin.file_name
        )));
    }
    let bytes = fetch.get(&pin.artifact()).map_err(Error::System)?;
    let got = content_sha256(&bytes);
    if !got.eq_ignore_ascii_case(&pin.sha256) {
        return Err(Error::Plan(format!(
            "{}'s download is {got}, not the pinned {}",
            pin.file_name, pin.sha256
        )));
    }
    Ok(bytes)
}

pub(super) fn publish(places: &Places, version_dir: &Path, file_name: &str) -> Result<(), Error> {
    let dest = places.install.join("bin").join(file_name);
    if dest.symlink_metadata().is_ok() {
        std::fs::remove_file(&dest).map_err(|source| Error::Io {
            path: dest.clone(),
            source,
        })?;
    }
    let source = version_dir.join(file_name);
    link_or_copy(&source, &dest)?;
    Ok(())
}

fn link_or_copy(source: &Path, dest: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source, dest).map_err(|error| Error::Io {
            path: dest.to_path_buf(),
            source: error,
        })
    }
    #[cfg(windows)]
    {
        // A symlink to a program needs a privilege Windows does not give an
        // ordinary install. The version folder still holds the bytes; `bin`
        // gets a copy, and a rollback writes that copy again.
        std::fs::copy(source, dest)
            .map(|_| ())
            .map_err(|error| Error::Io {
                path: dest.to_path_buf(),
                source: error,
            })
    }
}

pub(super) fn make_executable(path: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|source| {
            Error::Io {
                path: path.to_path_buf(),
                source,
            }
        })
    }
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
}

pub(super) fn caddyfile(domain: &str, email: &str) -> String {
    format!(
        r#"{{
    email {email}
}}

{domain} {{
    encode gzip zstd
    reverse_proxy 127.0.0.1:3001
}}
"#
    )
}

pub(super) fn unit_texts(places: &Places, domain: &str) -> Result<Vec<(String, String)>, Error> {
    let install = word(&places.install)?;
    let data = word(&places.data)?;
    let database = format!(
        "\
[Unit]\n\
Description=Yerly XL database (SurrealDB)\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
User={user}\n\
Group={user}\n\
EnvironmentFile={install}/secrets/database.env\n\
ExecStart={install}/bin/surreal start --bind 127.0.0.1:8000 --import-file {install}/secrets/namespace.surql surrealkv://{data}/database\n\
Restart=on-failure\n\
RestartSec=5\n\
NoNewPrivileges=true\n\
TimeoutStopSec=60\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n",
        user = SERVICE_USER,
    );
    let server = format!(
        "\
[Unit]\n\
Description=Yerly XL server\n\
After=xlarge-database.service\n\
Requires=xlarge-database.service\n\
\n\
[Service]\n\
Type=simple\n\
User={user}\n\
Group={user}\n\
Environment=XLARGE_LISTEN=127.0.0.1\n\
Environment=XLARGE_DB=ws://127.0.0.1:8000\n\
Environment=XLARGE_NS=yerly\n\
Environment=XLARGE_DB_USER=xlarge\n\
Environment=XLARGE_DB_PASS_FILE={install}/secrets/namespace_password\n\
Environment=XLARGE_DB_LEVEL=namespace\n\
Environment=XLARGE_FILES={data}/files\n\
Environment=XLARGE_TENANT=acme\n\
Environment=XLARGE_PUBLIC_URL=https://{domain}\n\
Environment=XLARGE_CLIENT_ADDRESS_HEADER=X-Forwarded-For\n\
Environment=XLARGE_TRUSTED_PROXY=127.0.0.1\n\
Environment=XLARGE_CLOUD_MODELS=closed\n\
Environment=RUST_LOG=info\n\
ExecStart={install}/bin/xlarge-server serve\n\
Restart=on-failure\n\
RestartSec=5\n\
NoNewPrivileges=true\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n",
        user = SERVICE_USER,
    );
    let caddy = format!(
        "\
[Unit]\n\
Description=Yerly XL Caddy\n\
After=xlarge-server.service\n\
Requires=xlarge-server.service\n\
\n\
[Service]\n\
Type=simple\n\
User={user}\n\
Group={user}\n\
ExecStart={install}/bin/caddy run --config {install}/Caddyfile --adapter caddyfile\n\
Restart=on-failure\n\
RestartSec=5\n\
NoNewPrivileges=true\n\
AmbientCapabilities=CAP_NET_BIND_SERVICE\n\
CapabilityBoundingSet=CAP_NET_BIND_SERVICE\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n",
        user = SERVICE_USER,
    );
    Ok(vec![
        ("xlarge-database.service".into(), database),
        ("xlarge-server.service".into(), server),
        ("xlarge-caddy.service".into(), caddy),
    ])
}

fn word(path: &Path) -> Result<String, Error> {
    let text = path.display().to_string();
    if text.chars().any(char::is_whitespace) {
        return Err(Error::Plan(format!(
            "{text} has a space, and systemd would split it"
        )));
    }
    Ok(text)
}

/// A path passed as one argument. A space is safe here: the host does not
/// join the arguments into a shell string. A newline is not, because it would
/// still break a unit file that was built from the same text.
pub(super) fn owned_path(path: &Path) -> Result<String, Error> {
    let text = path.display().to_string();
    if text.is_empty() || text.chars().any(|char| matches!(char, '\n' | '\r' | '\0')) {
        return Err(Error::Plan(format!("{text} cannot be an argument")));
    }
    Ok(text)
}

/// The last `lines` of a log, oldest first. A short log is returned whole.
pub(super) fn last_lines(text: &str, lines: usize) -> String {
    let kept: Vec<&str> = text.lines().rev().take(lines).collect();
    let mut out = String::new();
    for line in kept.into_iter().rev() {
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub(super) fn service_exists(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("already exists") || lower.contains("already loaded")
}

pub(super) fn read_env_file(path: &Path) -> Result<Vec<(String, String)>, Error> {
    let text = std::fs::read_to_string(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut pairs = Vec::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=')
            && !key.is_empty()
        {
            pairs.push((key.to_string(), value.to_string()));
        }
    }
    if pairs.is_empty() {
        return Err(Error::Plan(format!("{} names no values", path.display())));
    }
    Ok(pairs)
}

pub(super) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    std::fs::write(path, bytes).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub(super) fn read_current(install: &Path) -> Result<String, Error> {
    let path = install.join("current");
    let text = std::fs::read_to_string(&path).map_err(|source| Error::Io {
        path: path.clone(),
        source,
    })?;
    let version = text.trim();
    if version.is_empty() {
        return Err(Error::Plan(format!("{} names no version", path.display())));
    }
    Ok(version.to_string())
}

pub(super) fn copy_tree(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(to).map_err(|source| Error::Io {
        path: to.to_path_buf(),
        source,
    })?;
    let entries = std::fs::read_dir(from).map_err(|source| Error::Io {
        path: from.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::Io {
            path: from.to_path_buf(),
            source,
        })?;
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), &dest)
                .map_err(|source| Error::Io { path: dest, source })?;
        }
    }
    Ok(())
}
