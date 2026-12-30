use super::*;
use crate::fake::FakeSystem;
use crate::firewall::NoFirewall;
use crate::manifest::{Images, PinnedImage};
use crate::runtime::RUNTIME_ACTIONS;
use crate::update::sign_beside;
use std::time::Duration;

mod macos;
mod windows;

fn manifest(version: &str, digests: [char; 3]) -> ReleaseManifest {
    let image = |name: &str, digest: char| PinnedImage {
        image: name.to_string(),
        digest: format!("sha256:{}", digest.to_string().repeat(64)),
    };
    ReleaseManifest {
        database_version: None,
        version: version.to_string(),
        images: Images {
            database: image("surrealdb/surrealdb", digests[0]),
            server: image("ghcr.io/example/xlarge-server", digests[1]),
            caddy: image("caddy", digests[2]),
        },
    }
}

fn pin(role: &str, file_name: &str, version: &str, bytes: &[u8]) -> BinaryPin {
    BinaryPin {
        role: role.to_string(),
        file_name: file_name.to_string(),
        version: version.to_string(),
        sha256: content_sha256(bytes),
    }
}

fn programs(server: &[u8]) -> (Vec<BinaryPin>, MapFetch) {
    let surreal = b"surreal-bytes";
    let caddy = b"caddy-bytes";
    let pins = vec![
        pin("database", "surreal", SURREAL_VERSION, surreal),
        pin("server", "xlarge-server", "0.1.0", server),
        pin("caddy", "caddy", "fixture", caddy),
    ];
    let mut fetch = MapFetch::new();
    fetch.insert(pins[0].artifact(), surreal.to_vec());
    fetch.insert(pins[1].artifact(), server.to_vec());
    fetch.insert(pins[2].artifact(), caddy.to_vec());
    (pins, fetch)
}

struct Held {
    root: PathBuf,
    places: Places,
    host: FakeHost,
    fetch: MapFetch,
    pins: Vec<BinaryPin>,
    system: FakeSystem,
    env: Env,
}

impl Drop for Held {
    fn drop(&mut self) {
        set_halt(None);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn held(name: &str, server: &[u8]) -> Held {
    held_on(name, server, OsKind::Linux)
}

fn held_on(name: &str, server: &[u8], kind: OsKind) -> Held {
    let root = std::env::temp_dir().join(format!(
        "harbor-native-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let places = match kind {
        OsKind::Linux => Places::under(&root),
        OsKind::Macos => Places::macos_under(&root),
        OsKind::Windows => Places::windows_under(&root),
    };
    let (pins, mut fetch) = programs(server);
    let old = manifest("0.1.0", ['a', 'b', 'c']);
    let new = manifest("0.2.0", ['d', 'e', 'f']);
    let old_path = root.join("0.1.0.json");
    let old_text = serde_json::to_string_pretty(&old).expect("json") + "\n";
    std::fs::write(&old_path, &old_text).expect("manifest");
    sign_beside(&old_path, old_text.as_bytes());
    let text = serde_json::to_string_pretty(&new).expect("json") + "\n";
    let new_path = root.join("0.2.0.json");
    std::fs::write(&new_path, &text).expect("new manifest");
    let keys = sign_beside(&new_path, text.as_bytes());
    let _ = text;
    let next_server = b"server-2";
    let next = vec![
        pins[0].clone(),
        pin("server", "xlarge-server", "0.2.0", next_server),
        pins[2].clone(),
    ];
    fetch.insert(next[1].artifact(), next_server.to_vec());
    let backup_dir = root.join("backups");
    Held {
        root,
        places,
        host: FakeHost::default(),
        fetch,
        pins,
        system: FakeSystem::default(),
        env: Env {
            install_dir: places_install_placeholder(),
            backup_dir,
            domain: "xl.example.com".into(),
            email: "admin@example.com".into(),
            manifest: old_path,
            update_manifest: new_path,
            release_keys: keys,
            unsigned_manifest: false,
            service: "server".into(),
            backup_id: None,
            yes: true,
            purge: false,
            lines: 50,
            health: update::HealthCheck::at_once(),
            next_pins: next,
        },
    }
}

fn places_install_placeholder() -> PathBuf {
    PathBuf::from("/opt/yerly-xl")
}

fn native<'a>(held: &'a Held) -> Native<'a> {
    Native {
        host: &held.host,
        fetch: &held.fetch,
        system: &held.system,
        firewall: &NoFirewall,
        pins: &held.pins,
        places: held.places.clone(),
    }
}

#[test]
fn the_linux_folders_and_the_surreal_version_are_the_ones_spec_182_names() {
    let places = Places::linux();
    assert_eq!(places.install, Path::new("/opt/yerly-xl"));
    assert_eq!(places.data, Path::new("/var/lib/yerly-xl"));
    assert_eq!(places.units, Path::new("/etc/systemd/system"));
    assert_eq!(SERVICE_USER, "xlarge");
    assert_eq!(SURREAL_VERSION, "4.1.5");
    let upstream = include_str!("../../../../docs/upstream.toml");
    assert!(
        upstream.contains("name = \"surrealdb\""),
        "the pin is the surrealdb row"
    );
    assert!(
        upstream.contains("pin = \"4.1.5\""),
        "4.1.5 is the pinned server"
    );
    let units = unit_texts(&places, "xl.example.com").expect("units");
    let database = &units[0].1;
    assert!(database.contains("User=xlarge"));
    assert!(database.contains("--bind 127.0.0.1:8000"));
    assert!(database.contains("surrealkv:///var/lib/yerly-xl/database"));
    assert!(database.contains("EnvironmentFile=/opt/yerly-xl/secrets/database.env"));
    assert!(
        units[1]
            .1
            .contains("ExecStart=/opt/yerly-xl/bin/xlarge-server serve")
    );
    assert!(units[1].1.contains("XLARGE_FILES=/var/lib/yerly-xl/files"));
    assert!(units[2].1.contains("/opt/yerly-xl/bin/caddy run"));
    assert!(RUNTIME_ACTIONS.contains(&"uninstall"));
}

#[test]
fn the_linux_server_trusts_only_the_local_proxy_for_caller_addresses() {
    let units = unit_texts(&Places::linux(), "xl.example.com").expect("units");
    let server = &units[1].1;
    assert!(server.contains("Environment=XLARGE_CLIENT_ADDRESS_HEADER=X-Forwarded-For\n"));
    assert!(server.contains("Environment=XLARGE_TRUSTED_PROXY=127.0.0.1\n"));
}

#[test]
fn a_download_whose_checksum_is_not_the_pin_is_not_installed() {
    let mut world = held("bad-sum", b"server-1");
    world.pins[0].sha256 = "ab".repeat(32);
    let runtime = native(&world);
    let error = runtime.perform("install", &world.env).expect_err("refused");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    assert!(!world.places.install.exists(), "nothing was written");
    assert!(
        world.host.commands().is_empty(),
        "useradd was not run either"
    );
}

#[test]
fn install_writes_the_units_the_user_and_the_pinned_bytes() {
    let world = held("install", b"server-1");
    let runtime = native(&world);
    let installed = runtime.perform("install", &world.env).expect("install");
    assert!(installed["admin_password"].is_string());
    assert!(world.host.ran(
        "useradd",
        &[
            "--system",
            "--no-create-home",
            "--home-dir",
            &world.places.data.display().to_string(),
            "--shell",
            "/usr/sbin/nologin",
            "--user-group",
            "xlarge",
        ]
    ));
    assert!(
        world
            .host
            .ran("systemctl", &["enable", "--now", "xlarge-database.service"])
    );
    assert!(
        world
            .host
            .ran("systemctl", &["enable", "--now", "xlarge-server.service"])
    );
    assert!(
        world
            .host
            .ran("systemctl", &["enable", "--now", "xlarge-caddy.service"])
    );
    let unit =
        std::fs::read_to_string(world.places.units.join("xlarge-database.service")).expect("unit");
    assert!(unit.contains("User=xlarge"));
    assert!(unit.contains("127.0.0.1:8000"));
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("bytes"),
        b"surreal-bytes"
    );
    let again = runtime.perform("install", &world.env).expect("second");
    assert_eq!(installed["admin_password"], again["admin_password"]);
    let useradds = world
        .host
        .commands()
        .iter()
        .filter(|(program, _)| program == "useradd")
        .count();
    assert_eq!(useradds, 1, "the account is not created twice");
    let password_path = world
        .places
        .install
        .join("secrets")
        .join("admin_password")
        .display()
        .to_string();
    assert!(
        world.host.commands().iter().any(|(program, args)| {
            program.ends_with("xlarge-server")
                && args.windows(2).any(|pair| pair == ["--tenant", "acme"])
                && args
                    .windows(2)
                    .any(|pair| pair == ["--owner", "admin@example.com"])
                && args
                    .windows(2)
                    .any(|pair| pair == ["--owner-password-file", password_path.as_str()])
        }),
        "the native install did not create the first workspace owner"
    );
}

#[test]
fn a_dir_fetch_is_checked_the_same_way() {
    let world = held("dir", b"server-1");
    let dir = world.root.join("published");
    std::fs::create_dir_all(&dir).expect("dir");
    for (name, bytes) in [
        (world.pins[0].artifact(), &b"surreal-bytes"[..]),
        (world.pins[1].artifact(), &b"server-1"[..]),
        (world.pins[2].artifact(), &b"caddy-bytes"[..]),
    ] {
        std::fs::write(dir.join(name), bytes).expect("file");
    }
    let fetch = DirFetch { dir };
    let runtime = Native {
        host: &world.host,
        fetch: &fetch,
        system: &world.system,
        firewall: &NoFirewall,
        pins: &world.pins,
        places: world.places.clone(),
    };
    runtime.perform("install", &world.env).expect("install");
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("xlarge-server")).expect("server"),
        b"server-1"
    );
}

#[test]
fn backup_and_restore_put_the_files_and_the_database_back() {
    let mut world = held("restore", b"server-1");
    native(&world)
        .perform("install", &world.env)
        .expect("install");
    std::fs::write(world.places.data.join("files").join("note.txt"), b"kept\n").expect("note");
    *world.host.database.borrow_mut() = b"kept\n".to_vec();
    let backup = native(&world)
        .perform("backup", &world.env)
        .expect("backup");
    let id = backup["id"].as_str().expect("id").to_string();
    std::fs::write(
        world.places.data.join("files").join("note.txt"),
        b"changed\n",
    )
    .expect("change");
    *world.host.database.borrow_mut() = b"changed\n".to_vec();
    world.env.backup_id = Some(id);
    world.system.clock += Duration::from_secs(60);
    native(&world)
        .perform("restore", &world.env)
        .expect("restore");
    assert_eq!(
        std::fs::read(world.places.data.join("files").join("note.txt")).expect("note"),
        b"kept\n"
    );
    assert_eq!(world.host.database.borrow().as_slice(), b"kept\n");
}

/// The order and the undo are `backup::restore_stack`'s, shared with Compose.
/// This is that a native stack goes through it.
#[test]
fn a_native_restore_checks_first_and_puts_the_safety_copy_back_when_it_stops() {
    let mut world = held("restore-stops", b"server-1");
    native(&world)
        .perform("install", &world.env)
        .expect("install");
    let note = world.places.data.join("files").join("note.txt");
    std::fs::write(&note, b"kept\n").expect("note");
    *world.host.database.borrow_mut() = b"kept\n".to_vec();
    let backup = native(&world)
        .perform("backup", &world.env)
        .expect("backup");
    let id = backup["id"].as_str().expect("id").to_string();
    let export = world.env.backup_dir.join(&id).join("database.xlarge");
    std::fs::write(&note, b"changed\n").expect("change");
    *world.host.database.borrow_mut() = b"changed\n".to_vec();
    world.env.backup_id = Some(id);

    world.system.clock += Duration::from_secs(60);
    world.host.failing_imports.set(1);
    let said = native(&world)
        .perform("restore", &world.env)
        .expect_err("stopped half way")
        .to_string();
    let safety = backup::moment(&world.system);
    assert!(said.contains(&safety), "{said}");
    assert_eq!(world.host.database.borrow().as_slice(), b"changed\n");
    assert_eq!(std::fs::read(&note).expect("note"), b"changed\n");
    assert!(!world.places.data.join("files").join("maintenance").exists());

    std::fs::write(&export, b"ke").expect("cut short");
    let ran = world.host.commands().len();
    world.system.clock += Duration::from_secs(60);
    let _refused = native(&world)
        .perform("restore", &world.env)
        .expect_err("a backup that is not whole");
    assert_eq!(world.host.commands().len(), ran, "nothing was run");
    assert_eq!(world.host.database.borrow().as_slice(), b"changed\n");
}

#[test]
fn a_release_that_does_not_come_up_restores_the_data_and_the_old_programs() {
    let mut world = held("rollback", b"server-1");
    native(&world)
        .perform("install", &world.env)
        .expect("install");
    std::fs::write(world.places.data.join("files").join("note.txt"), b"kept\n").expect("note");
    *world.host.database.borrow_mut() = b"kept\n".to_vec();
    *world.host.files_dir.borrow_mut() = Some(world.places.data.join("files"));
    world.host.fail_server_once.set(true);
    world.system.clock += Duration::from_secs(60);
    let updated = native(&world)
        .perform("update", &world.env)
        .expect("update");
    assert_eq!(updated["rolled_back"], true);
    assert_eq!(
        std::fs::read_to_string(world.places.install.join("current"))
            .expect("current")
            .trim(),
        "0.1.0"
    );
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("xlarge-server")).expect("old"),
        b"server-1"
    );
    assert_eq!(
        std::fs::read(world.places.data.join("files").join("note.txt")).expect("note"),
        b"kept\n"
    );
    assert_eq!(world.host.database.borrow().as_slice(), b"kept\n");
    assert!(!world.places.data.join("files").join("maintenance").exists());
}

#[test]
fn an_update_stopped_after_the_swap_is_rolled_back_by_the_next_run() {
    let mut world = held("journal", b"server-1");
    native(&world)
        .perform("install", &world.env)
        .expect("install");
    world.system.clock += Duration::from_secs(60);
    set_halt(Some("swap"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    let updated = native(&world)
        .perform("update", &world.env)
        .expect("resume");
    assert_eq!(updated["rolled_back"], true);
    assert_eq!(
        std::fs::read_to_string(world.places.install.join("current"))
            .expect("current")
            .trim(),
        "0.1.0"
    );
    let journal: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(world.places.install.join(update::JOURNAL_FILE)).expect("journal"),
    )
    .expect("json");
    assert_eq!(journal["open"], false);
    assert_eq!(journal["kind"], "native");
}

/// A native install whose programs run SurrealDB 3.3.5, its store holding a
/// file of its own, and an update to programs that run 4.1.
fn on_3x(name: &str) -> Held {
    let mut world = held(name, b"server-1");
    let old_surreal = b"surreal-3-bytes";
    world.pins[0] = pin("database", "surreal", "3.3.5", old_surreal);
    world
        .fetch
        .insert(world.pins[0].artifact(), old_surreal.to_vec());
    native(&world)
        .perform("install", &world.env)
        .expect("install");
    std::fs::write(
        world.places.data.join("database").join("3x-store"),
        b"3.3.5 rows\n",
    )
    .expect("the 3.x store");
    *world.host.database.borrow_mut() = b"kept\n".to_vec();
    world.system.clock += Duration::from_secs(60);
    world
}

fn imports(world: &Held) -> usize {
    world
        .host
        .commands()
        .iter()
        .filter(|(_, args)| args.iter().any(|arg| arg == "import"))
        .count()
}

/// Spec: an existing 3.x store reaches SurrealDB 4.1 one way. The old server
/// backs it up on 3.3.5, the store is set aside whole, 4.1 starts on an empty
/// one, and the backup is imported into it.
#[test]
fn a_move_to_surrealdb_4_sets_the_3x_store_aside_and_imports_the_backup() {
    let world = on_3x("move");
    let updated = native(&world)
        .perform("update", &world.env)
        .expect("update");
    assert_eq!(updated["rolled_back"], false, "{updated}");
    let data = &world.places.data;
    assert!(
        !data.join("database").join("3x-store").exists(),
        "4.1 runs on a store of its own"
    );
    assert_eq!(
        std::fs::read(data.join("database-0.1.0").join("3x-store")).expect("kept"),
        b"3.3.5 rows\n",
        "the 3.x store is kept as it was"
    );
    assert_eq!(world.host.database.borrow().as_slice(), b"kept\n");
    let commands = world.host.commands();
    let export = commands
        .iter()
        .position(|(_, args)| args.iter().any(|arg| arg == "export"))
        .expect("the backup");
    let import = commands
        .iter()
        .position(|(_, args)| args.iter().any(|arg| arg == "import"))
        .expect("the import");
    assert!(
        commands[..export]
            .iter()
            .any(|(program, args)| program == "systemctl"
                && args == &["stop", "xlarge-server.service"]),
        "the writer is stopped before export"
    );
    assert!(export < import, "the backup is taken first");
    assert_eq!(imports(&world), 1);
    let history =
        std::fs::read_to_string(world.places.install.join(HISTORY_FILE)).expect("history");
    assert!(history.contains("\"moved_store\": true"), "{history}");
}

/// A move whose import fails starts 3.3.5 again on its own store, untouched:
/// nothing is restored over it. What 4.1 wrote is kept beside it.
#[test]
fn a_failed_move_starts_3x_again_on_its_untouched_store() {
    let world = on_3x("move-fails");
    world.host.failing_imports.set(1);
    let updated = native(&world)
        .perform("update", &world.env)
        .expect("update");
    assert_eq!(updated["rolled_back"], true, "{updated}");
    assert!(
        updated["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("SurrealDB 4.1.5")),
        "{updated}"
    );
    let data = &world.places.data;
    assert_eq!(
        std::fs::read(data.join("database").join("3x-store")).expect("back"),
        b"3.3.5 rows\n",
        "3.3.5 runs on its store as it was"
    );
    assert!(!data.join("database-0.1.0").exists());
    let left = std::fs::read_dir(data)
        .expect("data")
        .flatten()
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("database-0.2.0-")
        });
    assert!(left, "what 4.1 wrote is kept beside it");
    assert_eq!(imports(&world), 1, "nothing restored over the 3.x store");
    assert_eq!(
        std::fs::read_to_string(world.places.install.join("current"))
            .expect("current")
            .trim(),
        "0.1.0"
    );
    let surreal = world.places.install.join("bin").join("surreal");
    assert_eq!(std::fs::read(surreal).expect("surreal"), b"surreal-3-bytes");
    assert!(!data.join("files").join("maintenance").exists());
}

/// A move killed after the store was set aside is rolled back by the next run
/// onto the 3.x store.
#[test]
fn a_move_killed_after_the_store_was_set_aside_is_rolled_back_onto_it() {
    let world = on_3x("move-killed");
    set_halt(Some("set_aside"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    let updated = native(&world)
        .perform("update", &world.env)
        .expect("resume");
    assert_eq!(updated["rolled_back"], true);
    assert_eq!(
        std::fs::read(world.places.data.join("database").join("3x-store")).expect("back"),
        b"3.3.5 rows\n"
    );
    assert_eq!(imports(&world), 0);
}

/// Whether a folder of the data directory is named as the store a release
/// wrote and a backup, `database-<release>-<backup>`.
fn left_by(world: &Held, release: &str) -> Option<PathBuf> {
    std::fs::read_dir(&world.places.data)
        .expect("data")
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("database-{release}-"))
        })
        .map(|entry| entry.path())
}

fn journal_of(world: &Held) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(world.places.install.join(update::JOURNAL_FILE)).expect("journal"),
    )
    .expect("json")
}

/// 3.3.5 on its own store, the store 4.1 wrote intact beside it, the 3.x
/// programs published and the journal closed.
fn back_on_3x(world: &Held) {
    let data = &world.places.data;
    assert_eq!(
        std::fs::read(data.join("database").join("3x-store")).expect("the 3.x store"),
        b"3.3.5 rows\n",
        "3.3.5 runs on its own store"
    );
    assert!(!data.join("database-0.1.0").exists());
    let left = left_by(world, "0.2.0").expect("what 4.1 wrote is kept beside it");
    assert!(
        !left.join("3x-store").exists(),
        "the folder named as 4.1's store is not the 3.x store"
    );
    assert_eq!(
        std::fs::read_to_string(world.places.install.join("current"))
            .expect("current")
            .trim(),
        "0.1.0"
    );
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("surreal"),
        b"surreal-3-bytes"
    );
    assert_eq!(journal_of(world)["open"], false);
}

/// Review of c3a8f68, finding 1 (a): a failed move whose rollback stops after
/// the 3.x store went back. The next run finishes the rollback on that store:
/// it does not move it away, does not start 3.3.5 on an empty one, and
/// restores nothing over it.
#[test]
fn a_rollback_stopped_after_the_store_went_back_is_finished_on_that_store() {
    let world = on_3x("put-back-rerun");
    world.host.failing_imports.set(1);
    set_halt(Some("put_back"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    assert_eq!(journal_of(&world)["open"], true);
    let updated = native(&world)
        .perform("update", &world.env)
        .expect("the rollback is finished");
    assert_eq!(updated["rolled_back"], true, "{updated}");
    back_on_3x(&world);
    assert_eq!(imports(&world), 1, "nothing restored over the 3.x store");
    assert!(!world.places.data.join("files").join("maintenance").exists());
}

/// Review of c3a8f68, finding 1 (b): the rollback run once more, as if its
/// last save was lost and the kill came before the journal recorded the
/// put-back, finds the 3.x store in place and leaves both stores as they are.
#[test]
fn a_rollback_run_again_on_a_store_already_back_changes_nothing() {
    let world = on_3x("put-back-third");
    world.host.failing_imports.set(1);
    set_halt(Some("put_back"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    native(&world)
        .perform("update", &world.env)
        .expect("the rollback is finished");
    back_on_3x(&world);
    let left = left_by(&world, "0.2.0").expect("4.1's store");
    let mut journal = journal_of(&world);
    journal["open"] = serde_json::Value::Bool(true);
    let steps: Vec<serde_json::Value> = journal["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .filter(|step| !step.as_str().is_some_and(|s| s.starts_with("put_back")))
        .filter(|step| *step != "rolled_back")
        .cloned()
        .collect();
    journal["steps"] = serde_json::Value::Array(steps);
    std::fs::write(
        world.places.install.join(update::JOURNAL_FILE),
        serde_json::to_string_pretty(&journal).expect("json"),
    )
    .expect("journal");
    let updated = native(&world)
        .perform("update", &world.env)
        .expect("a third run");
    assert_eq!(updated["rolled_back"], true, "{updated}");
    back_on_3x(&world);
    assert_eq!(
        left_by(&world, "0.2.0"),
        Some(left),
        "4.1's store untouched"
    );
    assert_eq!(imports(&world), 1, "nothing restored over the 3.x store");
}

/// Review of c3a8f68, finding 1 (d): `xlarge rollback` stopped after the 3.x
/// store went back. The next run finishes it on that store and restores the
/// backup once, as a rollback by hand does.
#[test]
fn a_rollback_by_hand_stopped_after_the_store_went_back_is_finished_on_that_store() {
    let mut world = on_3x("put-back-by-hand");
    native(&world)
        .perform("update", &world.env)
        .expect("update");
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    world.system.clock += Duration::from_secs(60);
    set_halt(Some("put_back"));
    let error = native(&world)
        .perform("rollback", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    world.system.clock += Duration::from_secs(60);
    let rolled = native(&world)
        .perform("rollback", &world.env)
        .expect("the rollback is finished");
    assert_eq!(rolled["rolled_back"], true, "{rolled}");
    back_on_3x(&world);
    assert_eq!(world.host.database.borrow().as_slice(), b"kept\n");
    assert_eq!(imports(&world), 2, "the move's import and one restore");
}

/// Review of c3a8f68, finding 2 (c): an update killed inside the set-aside,
/// after the store was renamed and before the journal recorded it. The next
/// `update` or `rollback` puts the 3.x store back as `database`.
fn killed_inside_the_set_aside(name: &str, action: &str) {
    let world = on_3x(name);
    set_halt(Some("set_aside_renamed"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("killed");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    let data = &world.places.data;
    assert!(data.join("database-0.1.0").join("3x-store").exists());
    assert!(!data.join("database").exists());
    let rolled = native(&world)
        .perform(action, &world.env)
        .expect("the store is put back");
    assert_eq!(rolled["rolled_back"], true, "{rolled}");
    assert_eq!(
        std::fs::read(data.join("database").join("3x-store")).expect("back"),
        b"3.3.5 rows\n"
    );
    assert!(!data.join("database-0.1.0").exists());
    assert_eq!(imports(&world), 0, "nothing restored over the 3.x store");
    assert_eq!(journal_of(&world)["open"], false);
    assert!(!data.join("files").join("maintenance").exists());
}

#[test]
fn an_update_killed_inside_the_set_aside_is_put_back_by_the_next_update() {
    killed_inside_the_set_aside("set-aside-killed-update", "update");
}

#[test]
fn an_update_killed_inside_the_set_aside_is_put_back_by_a_rollback() {
    killed_inside_the_set_aside("set-aside-killed-rollback", "rollback");
}

/// Review of c3a8f68, finding 2: with the journal removed by hand and
/// maintenance still on, the refusal does not tell the operator to move away
/// the folder that may hold the live store.
#[test]
fn a_store_set_aside_by_an_unfinished_update_is_not_called_one_to_move_away() {
    let world = on_3x("set-aside-no-journal");
    set_halt(Some("set_aside_renamed"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("killed");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    std::fs::remove_file(world.places.install.join(update::JOURNAL_FILE)).expect("journal");
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("refused")
        .to_string();
    assert!(!error.contains("move it away before"), "{error}");
    assert!(error.contains("Do not move it away"), "{error}");
    assert!(error.contains("database-0.1.0"), "{error}");
}

/// A file only the store 4.1 wrote holds.
fn write_on_41(world: &Held) {
    std::fs::write(
        world.places.data.join("database").join("41-store"),
        b"4.1 rows\n",
    )
    .expect("4.1's store");
}

/// 3.3.5 never opens the store 4.1 wrote: that store is kept as
/// `database-0.2.0-<backup>`, `database` is an empty store, and the pre-move
/// backup is restored into it once.
fn restored_onto_an_empty_store(world: &Held, rolled: &serde_json::Value, imports_before: usize) {
    assert_eq!(rolled["rolled_back"], true, "{rolled}");
    let data = &world.places.data;
    let store: Vec<_> = std::fs::read_dir(data.join("database"))
        .expect("database")
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert!(
        store.is_empty(),
        "3.3.5 opens an empty store, not {store:?}"
    );
    let left = left_by(world, "0.2.0").expect("4.1's store is kept beside it");
    assert_eq!(
        std::fs::read(left.join("41-store")).expect("4.1's store"),
        b"4.1 rows\n"
    );
    assert_eq!(
        imports(world),
        imports_before + 1,
        "the backup is restored once"
    );
    assert_eq!(world.host.database.borrow().as_slice(), b"kept\n");
    assert_eq!(
        std::fs::read_to_string(world.places.install.join("current"))
            .expect("current")
            .trim(),
        "0.1.0"
    );
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("surreal"),
        b"surreal-3-bytes"
    );
    assert_eq!(journal_of(world)["open"], false);
    assert!(!data.join("files").join("maintenance").exists());
}

/// `xlarge rollback` after a completed move to 4.1. The update proved good
/// and `database-0.1.0` was removed; then the operator rolls back.
fn rolled_back_by_hand_with_the_3x_store_gone(mut world: Held) {
    native(&world)
        .perform("update", &world.env)
        .expect("update");
    write_on_41(&world);
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    let _ = std::fs::remove_dir_all(world.places.data.join("database-0.1.0"));
    world.system.clock += Duration::from_secs(60);
    let before = imports(&world);
    let rolled = native(&world)
        .perform("rollback", &world.env)
        .expect("rollback");
    restored_onto_an_empty_store(&world, &rolled, before);
}

/// Review of 890a944, finding 1: with the 3.x store set aside by the move
/// gone, `xlarge rollback` does not start 3.3.5 on the store 4.1 wrote.
#[test]
fn a_rollback_by_hand_whose_3x_store_is_gone_restores_onto_an_empty_store() {
    rolled_back_by_hand_with_the_3x_store_gone(on_3x("by-hand-3x-gone"));
}

/// Review of 890a944, finding 1: an install with no `database` folder before
/// the move. The set-aside made an empty one, 4.1 wrote it, and a rollback by
/// hand does not take it for the 3.x store.
#[test]
fn a_rollback_by_hand_of_a_move_from_no_store_restores_onto_an_empty_store() {
    let world = on_3x("by-hand-no-store");
    std::fs::remove_dir_all(world.places.data.join("database")).expect("no store");
    rolled_back_by_hand_with_the_3x_store_gone(world);
}

/// Review of 890a944, finding 1, the failed-move variant: a move stopped
/// after 4.1 started on its own store, with `database-0.1.0` gone before the
/// next run rolls it back.
#[test]
fn a_failed_move_whose_3x_store_is_gone_restores_onto_an_empty_store() {
    let world = on_3x("failed-3x-gone");
    set_halt(Some("start"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    write_on_41(&world);
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    std::fs::remove_dir_all(world.places.data.join("database-0.1.0")).expect("3.x store");
    let before = imports(&world);
    let rolled = native(&world)
        .perform("update", &world.env)
        .expect("the rollback");
    restored_onto_an_empty_store(&world, &rolled, before);
}

#[test]
fn empty_rollback_recovers_erasures_before_reopening() {
    for manual in [false, true] {
        for interrupted in [false, true] {
            let mut world = on_3x("ledger-rollback");
            let copies = vec![serde_json::json!({"tenant":"acme","entry":"one","number":1})];
            world.host.ledger.rows.replace(copies.clone());
            if manual {
                native(&world).perform("update", &world.env).expect("move");
            } else {
                set_halt(Some("start"));
                let stopped = native(&world)
                    .perform("update", &world.env)
                    .expect_err("failed move");
                set_halt(None);
                assert!(
                    matches!(&stopped, Error::Plan(step) if step == "stopped after start"),
                    "{stopped}"
                );
            }
            write_on_41(&world);
            std::fs::remove_dir_all(world.places.data.join("database-0.1.0")).unwrap();
            world.system.clock += Duration::from_secs(60);
            world.host.ledger.rows.borrow_mut().clear();
            let before = imports(&world);
            let rollback = || native(&world).perform("rollback", &world.env);
            if interrupted {
                set_halt(Some("restore_returned"));
                let _stopped = rollback().expect_err("after tenant receipt");
                set_halt(None);
                world.host.ledger.discard.set(true);
                let failure = rollback().expect_err("verification must fail");
                assert!(failure.to_string().contains("erasure"), "{failure}");
                assert!(world.places.data.join("files/maintenance").exists());
                assert!(journal_of(&world)["restored"].is_null());
                world.host.ledger.discard.set(false);
            }
            let rolled = rollback().expect("rollback");
            restored_onto_an_empty_store(&world, &rolled, before);
            assert_eq!(*world.host.ledger.rows.borrow(), copies, "manual={manual}");
        }
    }
}

/// The rollback above killed after it kept 4.1's store aside and made the
/// empty one, before the journal recorded the put-back. The next run does
/// not take that empty store for the 3.x one: it restores the backup into it.
#[test]
fn a_rollback_killed_after_it_emptied_the_store_restores_on_the_next_run() {
    let world = on_3x("emptied-killed");
    set_halt(Some("start"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    write_on_41(&world);
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    std::fs::remove_dir_all(world.places.data.join("database-0.1.0")).expect("3.x store");
    set_halt(Some("put_back_emptied"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("killed");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    assert!(left_by(&world, "0.2.0").is_some(), "4.1's store kept aside");
    let before = imports(&world);
    let rolled = native(&world)
        .perform("update", &world.env)
        .expect("the rollback is finished");
    restored_onto_an_empty_store(&world, &rolled, before);
}

/// Review of ad937e2, finding 1: `database-0.2.0-<B1>` left by an earlier
/// rollback of the same record is no proof that this rollback put the 3.x
/// store back. With `database-0.1.0` gone, `xlarge rollback --backup B1` is
/// refused: 3.3.5 never opens the store 4.1 wrote, and nothing is imported.
#[test]
fn a_rollback_naming_an_older_backup_whose_left_folder_exists_is_refused() {
    let mut world = on_3x("older-backup-left");
    let first = native(&world)
        .perform("update", &world.env)
        .expect("the first move");
    let b1 = first["backup"].as_str().expect("B1").to_string();
    write_on_41(&world);
    world.system.clock += Duration::from_secs(60);
    native(&world)
        .perform("rollback", &world.env)
        .expect("the first rollback");
    let data = world.places.data.clone();
    let l1 = data.join(format!("database-0.2.0-{b1}"));
    assert!(l1.join("41-store").exists(), "the first rollback keeps L1");
    world.system.clock += Duration::from_secs(60);
    let second = native(&world)
        .perform("update", &world.env)
        .expect("the second move");
    assert_eq!(second["rolled_back"], false, "{second}");
    assert_ne!(second["backup"].as_str(), Some(b1.as_str()));
    std::fs::write(data.join("database").join("41-store"), b"4.1 rows, again\n")
        .expect("4.1's store");
    std::fs::remove_dir_all(data.join("database-0.1.0")).expect("the 3.x store");
    world.system.clock += Duration::from_secs(60);
    world.env.backup_id = Some(b1.clone());
    let before = imports(&world);
    let error = native(&world)
        .perform("rollback", &world.env)
        .expect_err("refused")
        .to_string();
    assert!(error.contains(&format!("database-0.2.0-{b1}")), "{error}");
    assert!(error.contains("database-0.1.0"), "{error}");
    assert_eq!(imports(&world), before, "nothing imported");
    assert_ne!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("surreal"),
        b"surreal-3-bytes",
        "SurrealDB stays at 4.x"
    );
    assert_eq!(
        std::fs::read_to_string(world.places.install.join("current"))
            .expect("current")
            .trim(),
        "0.2.0"
    );
    assert_eq!(
        std::fs::read(data.join("database").join("41-store")).expect("4.1's store"),
        b"4.1 rows, again\n",
        "4.1's store untouched"
    );
    assert_eq!(
        std::fs::read(l1.join("41-store")).expect("L1"),
        b"4.1 rows\n",
        "L1 untouched"
    );
}

/// Review of e8284b4, finding 1: a move killed inside the set-aside (B1) and
/// put back, then a completed move (B2) whose 4.1 store holds data. Returns
/// B1's id; `database` is 4.1's store and `database-0.1.0` the 3.x one.
fn an_interrupted_move_then_a_completed_one(world: &mut Held) -> String {
    set_halt(Some("set_aside_renamed"));
    let error = native(world)
        .perform("update", &world.env)
        .expect_err("killed");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    let b1 = journal_of(world)["backup"]
        .as_str()
        .expect("B1")
        .to_string();
    let resumed = native(world)
        .perform("rollback", &world.env)
        .expect("the store is put back");
    assert_eq!(resumed["rolled_back"], true, "{resumed}");
    world.system.clock += Duration::from_secs(60);
    let second = native(world)
        .perform("update", &world.env)
        .expect("the second move");
    assert_eq!(second["rolled_back"], false, "{second}");
    assert_ne!(second["backup"].as_str(), Some(b1.as_str()));
    write_on_41(world);
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    world.system.clock += Duration::from_secs(60);
    world.env.backup_id = Some(b1.clone());
    b1
}

/// Nothing changed: 4.x programs, `current` 0.2.0, 4.1's store and the 3.x
/// store as they were, nothing imported.
fn nothing_changed_on_41(world: &Held, imports_before: usize) {
    let data = &world.places.data;
    assert_eq!(imports(world), imports_before, "nothing imported");
    assert_ne!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("surreal"),
        b"surreal-3-bytes",
        "SurrealDB stays at 4.x"
    );
    assert_eq!(
        std::fs::read_to_string(world.places.install.join("current"))
            .expect("current")
            .trim(),
        "0.2.0"
    );
    assert_eq!(
        std::fs::read(data.join("database").join("41-store")).expect("4.1's store"),
        b"4.1 rows\n",
        "4.1's store untouched"
    );
    assert_eq!(
        std::fs::read(data.join("database-0.1.0").join("3x-store")).expect("3.x store"),
        b"3.3.5 rows\n",
        "the 3.x store untouched"
    );
    assert_eq!(world.host.database.borrow().as_slice(), b"written on 4.1\n");
}

/// Review of e8284b4, finding 1: the interrupted move's backup B1 is not one
/// to roll back to. `xlarge rollback --backup B1 --yes` is refused and 3.3.5
/// never starts on, or imports into, the store 4.1 wrote.
#[test]
fn a_rollback_to_the_backup_of_an_interrupted_move_is_refused() {
    let mut world = on_3x("interrupted-b1");
    let b1 = an_interrupted_move_then_a_completed_one(&mut world);
    let before = imports(&world);
    let error = native(&world)
        .perform("rollback", &world.env)
        .expect_err("refused")
        .to_string();
    assert!(error.contains(&b1), "{error}");
    nothing_changed_on_41(&world, before);
}

/// Review of e8284b4, finding 1, with B1 recorded as e8284b4 recorded it
/// (`moved_store: false`): the store's own marker says SurrealDB 4.1 wrote
/// it, so 3.3.5 is not started on it, and the refusal names the folders.
#[test]
fn a_rollback_never_starts_3x_on_a_store_4x_wrote() {
    let mut world = on_3x("interrupted-b1-old-history");
    let b1 = an_interrupted_move_then_a_completed_one(&mut world);
    let path = world.places.install.join(HISTORY_FILE);
    let mut history: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| "{}".into()))
            .unwrap_or_else(|_| serde_json::json!({}));
    let mut entries = history["entries"].as_array().cloned().unwrap_or_default();
    if !entries.iter().any(|entry| entry["backup"] == b1.as_str()) {
        entries.push(serde_json::json!({
            "backup": b1,
            "backup_dir": world.env.backup_dir,
            "from_version": "0.1.0",
            "to_version": "0.2.0",
        }));
    }
    for entry in &mut entries {
        if entry["backup"] == b1.as_str() {
            entry["moved_store"] = serde_json::Value::Bool(false);
        }
    }
    history["entries"] = serde_json::Value::Array(entries);
    std::fs::write(&path, serde_json::to_string_pretty(&history).expect("json")).expect("history");
    let before = imports(&world);
    let error = native(&world)
        .perform("rollback", &world.env)
        .expect_err("refused")
        .to_string();
    let data = &world.places.data;
    assert!(
        error.contains(&data.join("database").display().to_string()),
        "{error}"
    );
    assert!(error.contains("database-0.1.0"), "{error}");
    assert!(error.contains("4.1"), "{error}");
    nothing_changed_on_41(&world, before);
}

/// A write made once the restore is done, which a second restore would erase.
const WRITTEN_AFTER: &[u8] = b"written after the restore\n";

/// Review of e8284b4, finding 2: a rollback whose restore is done is stopped
/// before its journal closes (`halt`, or a history that cannot be written),
/// a write follows, and `resume` runs it again. The backup was imported
/// exactly once and the write is still there.
fn a_finished_restore_is_not_run_again(
    world: &Held,
    first: &str,
    halt: Option<&'static str>,
    resume: &str,
    imports_before: usize,
) {
    set_halt(halt);
    let error = native(world)
        .perform(first, &world.env)
        .expect_err("stopped");
    set_halt(None);
    assert_eq!(journal_of(world)["open"], true, "{error}");
    assert_eq!(
        imports(world),
        imports_before + 1,
        "the backup was restored: {error}"
    );
    assert_eq!(world.host.database.borrow().as_slice(), b"kept\n");
    let _ = std::fs::remove_dir(world.places.install.join(HISTORY_FILE));
    *world.host.database.borrow_mut() = WRITTEN_AFTER.to_vec();
    let rolled = native(world)
        .perform(resume, &world.env)
        .expect("the rollback is finished");
    assert_eq!(rolled["rolled_back"], true, "{rolled}");
    assert_eq!(
        imports(world),
        imports_before + 1,
        "the backup is imported once"
    );
    assert_eq!(
        world.host.database.borrow().as_slice(),
        WRITTEN_AFTER,
        "the write made after the restore is kept"
    );
    assert_eq!(journal_of(world)["open"], false);
    assert!(!world.places.data.join("files").join("maintenance").exists());
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("surreal"),
        b"surreal-3-bytes"
    );
}

/// A completed move to 4.1, then data written on it; `xlarge rollback` next.
fn moved_and_written(name: &str) -> (Held, usize) {
    let mut world = on_3x(name);
    native(&world)
        .perform("update", &world.env)
        .expect("update");
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    world.system.clock += Duration::from_secs(60);
    let before = imports(&world);
    (world, before)
}

/// A move stopped after 4.1 started, with `database-0.1.0` gone: the next run
/// rolls back onto an empty store and restores the backup.
fn failed_with_the_3x_store_gone(name: &str) -> (Held, usize) {
    let world = on_3x(name);
    set_halt(Some("start"));
    let error = native(&world)
        .perform("update", &world.env)
        .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    set_halt(None);
    write_on_41(&world);
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    std::fs::remove_dir_all(world.places.data.join("database-0.1.0")).expect("3.x store");
    let before = imports(&world);
    (world, before)
}

#[test]
fn a_rollback_by_hand_stopped_right_after_the_import_does_not_import_again() {
    let (world, before) = moved_and_written("restored-by-hand");
    a_finished_restore_is_not_run_again(&world, "rollback", Some("restored"), "rollback", before);
}

#[test]
fn a_rollback_by_hand_stopped_after_maintenance_ended_does_not_import_again() {
    let (world, before) = moved_and_written("maintenance-off-by-hand");
    a_finished_restore_is_not_run_again(
        &world,
        "rollback",
        Some("rollback_maintenance_off"),
        "update",
        before,
    );
}

#[test]
fn a_rollback_onto_an_empty_store_stopped_after_maintenance_ended_does_not_import_again() {
    let (world, before) = failed_with_the_3x_store_gone("maintenance-off-empty");
    a_finished_restore_is_not_run_again(
        &world,
        "update",
        Some("rollback_maintenance_off"),
        "rollback",
        before,
    );
}

/// The history cannot be written (a folder stands where the file goes), so
/// `remember` fails after the restore; the next run does not restore again.
#[test]
fn a_rollback_whose_history_cannot_be_written_does_not_import_again() {
    let (world, before) = failed_with_the_3x_store_gone("remember-fails");
    std::fs::create_dir_all(world.places.install.join(HISTORY_FILE)).expect("a folder");
    a_finished_restore_is_not_run_again(&world, "update", None, "update", before);
}

/// `xlarge rollback` after a move puts the 3.x store back and restores the
/// pre-move backup on 3.3.5, the rollback the deployment guide gives.
#[test]
fn a_rollback_by_hand_after_a_move_restores_the_backup_on_3x() {
    let mut world = on_3x("move-back");
    native(&world)
        .perform("update", &world.env)
        .expect("update");
    *world.host.database.borrow_mut() = b"written on 4.1\n".to_vec();
    world.system.clock += Duration::from_secs(60);
    let plan = native(&world)
        .perform(
            "rollback",
            &Env {
                yes: false,
                ..world.env.clone()
            },
        )
        .expect("plan");
    assert!(plan.to_string().contains("set aside"), "{plan}");
    world.env.yes = true;
    let rolled = native(&world)
        .perform("rollback", &world.env)
        .expect("rollback");
    assert_eq!(rolled["rolled_back"], true, "{rolled}");
    let data = &world.places.data;
    assert_eq!(
        std::fs::read(data.join("database").join("3x-store")).expect("back"),
        b"3.3.5 rows\n"
    );
    assert_eq!(world.host.database.borrow().as_slice(), b"kept\n");
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("surreal"),
        b"surreal-3-bytes"
    );
}

#[test]
fn a_bad_signature_is_refused_before_the_programs_change() {
    let world = held("sig", b"server-1");
    let runtime = native(&world);
    runtime.perform("install", &world.env).expect("install");
    std::fs::write(
        format!("{}.sig", world.env.update_manifest.display()),
        "nope\n",
    )
    .expect("bad sig");
    let error = runtime.perform("update", &world.env).expect_err("refused");
    assert!(matches!(error, Error::Signature(_)), "{error}");
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("xlarge-server")).expect("same"),
        b"server-1"
    );
}

#[test]
fn uninstall_keeps_the_data_unless_purge_is_asked() {
    let world = held("uninstall", b"server-1");
    let runtime = native(&world);
    runtime.perform("install", &world.env).expect("install");
    std::fs::write(world.places.data.join("files").join("note.txt"), b"kept\n").expect("note");
    let removed = runtime.perform("uninstall", &world.env).expect("uninstall");
    assert_eq!(removed["data_kept"], true);
    assert!(!world.places.units.join("xlarge-server.service").exists());
    assert!(!world.places.install.join("bin").exists());
    assert_eq!(
        std::fs::read(world.places.data.join("files").join("note.txt")).expect("kept"),
        b"kept\n"
    );
    runtime.perform("install", &world.env).expect("back");
    let mut env = world.env.clone();
    env.purge = true;
    runtime.perform("uninstall", &env).expect("purge");
    assert!(!world.places.data.exists());
}

/// Windows and macOS are the same [`Runtime`] as Linux. The host is a
/// fake, so this never calls systemd, launchd or the Service Control
/// Manager on this machine.
#[test]
fn every_runtime_action_runs_on_windows_and_on_macos() {
    for kind in [OsKind::Windows, OsKind::Macos] {
        let name = match kind {
            OsKind::Windows => "walk-win",
            OsKind::Macos => "walk-mac",
            OsKind::Linux => "walk-linux",
        };
        let mut world = held_on(name, b"server-1", kind);
        for action in RUNTIME_ACTIONS {
            if matches!(*action, "restore" | "update" | "rollback") {
                world.system.clock += Duration::from_secs(60);
            }
            let value = native(&world)
                .perform(action, &world.env)
                .unwrap_or_else(|error| panic!("{kind:?} {action} failed: {error}"));
            assert!(value.is_object(), "{kind:?} {action} returned {value}");
            assert_eq!(
                value["harbor"],
                crate::transport::VERSION,
                "{kind:?} {action}"
            );
            if *action == "backup" {
                world.env.backup_id = Some(
                    value["id"]
                        .as_str()
                        .unwrap_or_else(|| panic!("{action} named no id"))
                        .to_string(),
                );
            }
            if *action == "update" {
                world.env.backup_id = Some(
                    value["backup"]
                        .as_str()
                        .unwrap_or_else(|| panic!("{action} named no backup"))
                        .to_string(),
                );
            }
        }
        let programs: Vec<String> = world
            .host
            .commands()
            .into_iter()
            .map(|(program, _)| program)
            .collect();
        assert!(
            programs.iter().all(|program| program != "systemctl"),
            "{kind:?} ran systemd: {programs:?}"
        );
        assert!(
            world.places.data.join("files").is_dir(),
            "{kind:?} uninstall removed the data"
        );
        match kind {
            OsKind::Windows => {
                assert!(programs.iter().any(|program| program == "sc.exe"));
                assert!(world.host.ran("sc.exe", &["delete", "xlarge-database"]));
            }
            OsKind::Macos => {
                assert!(programs.iter().any(|program| program == "launchctl"));
                assert!(world.host.ran(
                    "launchctl",
                    &["bootout", "system/tech.yerly.xlarge.database"]
                ));
            }
            OsKind::Linux => {}
        }
    }
}

#[cfg(unix)]
#[test]
fn recovery_empty_store_belongs_to_the_service_before_restart() {
    use std::os::unix::fs::PermissionsExt;
    for pause in [false, true] {
        let (world, _) =
            failed_with_the_3x_store_gone(if pause { "resume-owner" } else { "empty-owner" });
        let store = world.places.data.join("database");
        if pause {
            set_halt(Some("put_back"));
            let _ = native(&world)
                .perform("update", &world.env)
                .expect_err("paused");
            set_halt(None);
            std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o755))
                .expect("simulate root mode");
        }
        let start = world.host.commands().len();
        native(&world)
            .perform("update", &world.env)
            .expect("rollback");
        let commands = world.host.commands();
        let mut before_restart = commands[start..]
            .iter()
            .take_while(|(cmd, args)| !(cmd == "systemctl" && args[0] == "restart"));
        assert!(before_restart.any(|(cmd, args)| cmd == "chown"
            && args.contains(&"xlarge:xlarge".to_string())
            && args.contains(&store.display().to_string())));
        assert_eq!(
            store.metadata().expect("store").permissions().mode() & 0o777,
            0o700
        );
    }
}

#[test]
fn recovery_verifies_a_returned_restore_without_deleting_again() {
    for resume in ["update", "rollback"] {
        for first in ["rollback", "update"] {
            let name = format!("restore-returned-{first}-{resume}");
            let (world, before) = if first == "rollback" {
                moved_and_written(&name)
            } else {
                failed_with_the_3x_store_gone(&name)
            };
            set_halt(Some("restore_returned"));
            let _ = native(&world)
                .perform(first, &world.env)
                .expect_err("paused");
            set_halt(None);
            assert_eq!(imports(&world), before + 1);
            let start = world.host.commands().len();
            *world.host.database.borrow_mut() = WRITTEN_AFTER.to_vec();
            // Left by an earlier check that was killed, each under a second
            // name: this check's export goes into neither file.
            let left = [".rollback-check.xlarge", ".rollback-check.xlarge.part"];
            for name in left {
                let kept = world.root.join(format!("kept{name}"));
                std::fs::write(&kept, "kept").expect("left");
                std::fs::hard_link(&kept, world.env.backup_dir.join(name)).expect("named");
            }
            native(&world).perform(resume, &world.env).expect("resume");
            for name in left {
                let kept = std::fs::read(world.root.join(format!("kept{name}")));
                assert_eq!(kept.expect("kept"), b"kept");
                assert!(!world.env.backup_dir.join(name).exists());
            }
            assert_eq!(imports(&world), before + 1);
            let commands = world.host.commands();
            for (action, expected) in [("delete", false), ("export", true), ("restore-check", true)]
            {
                assert_eq!(
                    commands[start..]
                        .iter()
                        .any(|(_, args)| args.iter().any(|arg| arg == action)),
                    expected,
                    "{action}"
                );
            }
            assert_eq!(world.host.database.borrow().as_slice(), WRITTEN_AFTER);
            assert_eq!(journal_of(&world)["open"], false);
        }
    }
}

#[test]
fn recovery_leaves_an_unverified_store_in_maintenance() {
    let (world, before) = failed_with_the_3x_store_gone("restore-incomplete");
    world.host.failing_imports.set(1);
    let _ = native(&world)
        .perform("update", &world.env)
        .expect_err("partial import");
    assert!(
        journal_of(&world)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .any(|s| s == "restoring")
    );
    let _ = native(&world)
        .perform("update", &world.env)
        .expect_err("no proof of import");
    assert_eq!(imports(&world), before + 1);
    assert!(world.places.data.join("files/maintenance").exists());
    assert_eq!(journal_of(&world)["open"], true);
}

#[test]
fn recovery_rejects_a_broken_live_export_without_replaying_the_backup() {
    let (world, before) = moved_and_written("restore-broken");
    set_halt(Some("restore_returned"));
    let _ = native(&world)
        .perform("rollback", &world.env)
        .expect_err("paused");
    set_halt(None);
    *world.host.database.borrow_mut() = b"truncated".to_vec();
    let _ = native(&world)
        .perform("update", &world.env)
        .expect_err("live export cannot be replayed");
    assert_eq!(imports(&world), before + 1);
    assert!(world.places.data.join("files/maintenance").exists());
    assert_eq!(journal_of(&world)["open"], true);
    assert!(!world.env.backup_dir.join(".rollback-check.xlarge").exists());
}

#[test]
fn healthy_update_finishes_history_once_through_either_command() {
    for command in ["update", "rollback"] {
        let world = on_3x(&format!("healthy-tail-{command}"));
        set_halt(Some("health"));
        let stopped = native(&world)
            .perform("update", &world.env)
            .expect_err("stop");
        set_halt(None);
        assert!(
            matches!(&stopped, Error::Plan(step) if step == "stopped after health"),
            "{stopped}"
        );
        let backup = journal_of(&world)["backup"].clone();
        let before = imports(&world);
        assert!(world.places.data.join("files/maintenance").exists());
        native(&world).perform(command, &world.env).expect("resume");
        assert!(!world.places.data.join("files/maintenance").exists());
        assert_eq!(imports(&world), before);
        assert_eq!(journal_of(&world)["open"], false);
        let history: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(world.places.install.join(HISTORY_FILE)).expect("history"),
        )
        .expect("json");
        assert_eq!(history["entries"][0]["backup"], backup);
        assert_eq!(history["entries"].as_array().unwrap().len(), 1);
    }
}
