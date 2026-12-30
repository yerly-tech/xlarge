use super::*;
use crate::fake::{FakeDocker, FakeSystem};
use crate::manifest::{Images, PinnedImage};
use crate::signature::ReleaseKeys;

mod plan;
mod run;

fn manifest(version: &str, digests: [char; 3]) -> ReleaseManifest {
    let image = |name: &str, digest: char| PinnedImage {
        image: name.to_string(),
        digest: format!("sha256:{}", digest.to_string().repeat(64)),
    };
    ReleaseManifest {
        database_version: Some(crate::manifest::BEFORE_4.into()),
        version: version.to_string(),
        images: Images {
            database: image("surrealdb/surrealdb", digests[0]),
            server: image("ghcr.io/example/xlarge-server", digests[1]),
            caddy: image("caddy", digests[2]),
        },
    }
}

fn temp_folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "harbor-update-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("install")).expect("install folder");
    folder
}

/// An install folder with the old release in it, and the new release
/// written beside it: `(request, public keys, folder)`.
fn prepared(name: &str, tamper: bool) -> (UpdateRequest, ReleaseKeys, PathBuf) {
    prepared_with(name, tamper, None)
}

/// `prepared`, with the new release naming the SurrealDB it runs.
fn prepared_with(
    name: &str,
    tamper: bool,
    database: Option<&str>,
) -> (UpdateRequest, ReleaseKeys, PathBuf) {
    let folder = temp_folder(name);
    let install = folder.join("install");
    let old = manifest("0.1.0", ['a', 'b', 'c']);
    let mut new = manifest("0.2.0", ['d', 'e', 'f']);
    new.database_version = Some(database.unwrap_or(crate::manifest::BEFORE_4).into());
    std::fs::write(
        install.join("release.json"),
        serde_json::to_string_pretty(&old).expect("json"),
    )
    .expect("release.json");
    let plan = crate::InstallPlan::new(
        crate::Answers {
            install_dir: install.clone(),
            backup_dir: folder.join("backups"),
            ..crate::Answers::default()
        },
        old,
    )
    .expect("plan");
    std::fs::write(
        install.join("compose.yml"),
        crate::install::compose_yaml(&plan),
    )
    .expect("compose.yml");

    if database.is_some() {
        // An installed 3.3.5 manifest predates database_version.
        let mut legacy = plan.manifest.clone();
        legacy.database_version = None;
        write_manifest(&install, &legacy).unwrap();
        let secrets = install.join("secrets");
        crate::install::private_folder(&secrets).unwrap();
        for path in ["namespace.surql", "admin_password", "namespace_password"] {
            crate::install::write(&secrets.join(path), "test", true).unwrap();
        }
        std::fs::write(install.join("Caddyfile"), "test").unwrap();
    }
    let mut text = serde_json::to_string_pretty(&new).expect("json") + "\n";
    if tamper {
        text = text.replace("0.2.0", "0.2.1");
    }
    let release = folder.join("release.json.new");
    std::fs::write(&release, &text).expect("manifest");
    let keys = if tamper {
        // Signed for the untampered text, so neither side may verify.
        sign_beside(
            &release,
            serde_json::to_string_pretty(&new).expect("json").as_bytes(),
        )
    } else {
        sign_beside(&release, text.as_bytes())
    };
    let request = UpdateRequest {
        install_dir: install,
        backup_dir: folder.join("backups"),
        source: ReleaseSource::File(release),
        keys,
    };
    let keys = request.keys.clone();
    (request, keys, folder)
}

/// A stack on SurrealDB 3.x, its workspace in the store compose.yml opens.
fn on_3x(rows: &[u8]) -> FakeDocker {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    FakeDocker {
        workspace: RefCell::new(Some(crate::fake::WorkspaceBytes::new(
            rows.to_vec(),
            BTreeMap::from([("note.txt".into(), b"file-before\n".to_vec())]),
        ))),
        store: RefCell::new(Some(crate::manifest::compose_store("3.3.5"))),
        ..FakeDocker::default()
    }
}

fn position(execs: &[crate::fake::Exec], word: &str) -> Vec<usize> {
    execs
        .iter()
        .enumerate()
        .filter(|(_, exec)| exec.command.iter().any(|got| got == word))
        .map(|(at, _)| at)
        .collect()
}
