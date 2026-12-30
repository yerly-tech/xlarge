use std::cell::{RefCell, RefMut};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::model::written_out;
#[cfg(unix)]
use super::take::{restrict_tree, with_server_read_access};
use super::*;
use crate::Error;
use crate::fake::{FakeDocker, FakeSystem, WorkspaceBytes, at};
use crate::manifest::{Images, PinnedImage, ReleaseManifest};
use crate::status::StatusReport;

fn temp_folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "harbor-backup-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp folder");
    folder
}

fn stack(folder: &Path) -> BackupRequest {
    let install = folder.join("install");
    std::fs::create_dir_all(&install).expect("install folder");
    let manifest = ReleaseManifest {
        database_version: Some(crate::manifest::BEFORE_4.into()),
        version: "0.1.0".into(),
        images: Images {
            database: PinnedImage {
                image: "surrealdb/surrealdb".into(),
                digest: format!("sha256:{}", "a".repeat(64)),
            },
            server: PinnedImage {
                image: "ghcr.io/example/xlarge-server".into(),
                digest: format!("sha256:{}", "b".repeat(64)),
            },
            caddy: PinnedImage {
                image: "caddy".into(),
                digest: format!("sha256:{}", "c".repeat(64)),
            },
        },
    };
    std::fs::write(
        install.join("release.json"),
        serde_json::to_string_pretty(&manifest).expect("json"),
    )
    .expect("release.json");
    BackupRequest::new(install, folder.join("backups"))
}

/// A backup folder with `count` older backups in it, a day apart.
fn older_backups(request: &BackupRequest, count: usize) -> Vec<String> {
    let mut ids = Vec::new();
    for day in 1..=count {
        let id = format!("202605{day:02}T120000Z");
        let folder = request.backup_dir.join(&id);
        std::fs::create_dir_all(&folder).expect("backup folder");
        std::fs::write(folder.join("database.xlarge"), "rows").expect("export");
        let backup = Backup {
            id: id.clone(),
            time: written_out(&id),
            version: Some("0.1.0".into()),
            tenant: TENANT.into(),
            bytes: 4,
            files: 1,
        };
        seal(&folder, backup).expect("seal");
        ids.push(id);
    }
    ids
}

#[test]
fn a_backup_writes_the_export_and_the_data_folder_under_one_name() {
    let folder = temp_folder("take");
    let request = stack(&folder);
    let system = FakeSystem::default();
    let docker = FakeDocker::default();
    let plan = BackupPlan::new(&request, &system).expect("plan");
    let taken = backup(&plan, &docker).expect("backup");

    let id = moment(&system);
    assert_eq!(taken.id, id);
    assert_eq!(taken.version.as_deref(), Some("0.1.0"));
    assert_eq!(taken.tenant, TENANT);
    let folder_of = request.backup_dir.join(&id);
    assert!(folder_of.join("backup.json").is_file());
    assert!(folder_of.join("database.xlarge").is_file());
    assert!(
        folder_of.join("files").is_dir(),
        "the data folder is copied"
    );
    assert!(!request.backup_dir.join(format!(".{id}.part")).exists());

    let execs = docker.execs.borrow();
    assert!(
        execs[0].starts_with(
            "xlarge-server",
            &["admin", "tenant", "export", "--tenant", TENANT]
        ),
        "the export the server already offers is reused: {:?}",
        execs[0]
    );
    let copies = docker.copies.borrow();
    assert!(
        copies
            .iter()
            .any(|(from, _)| from == "server:/tmp/xlarge-backup.xlarge")
    );
    assert!(
        copies
            .iter()
            .any(|(from, _)| from == "server:/srv/xlarge/files")
    );

    let listed = list(&request.backup_dir).expect("list");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].id, id);
    assert!(listed.entries[0].files >= 2);
    verify(&folder_of).expect("the backup matches its checksum and its count");
    let mut bytes = std::fs::read(folder_of.join("database.xlarge")).expect("export");
    bytes.push(b'x');
    std::fs::write(folder_of.join("database.xlarge"), bytes).expect("tamper");
    let error = verify(&folder_of).expect_err("a changed byte is refused");
    assert!(matches!(error, Error::Plan(_)), "{error:?}");
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_backup_and_everything_in_it_is_private_even_when_the_folder_already_exists() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let folder = temp_folder("private");
    let request = stack(&folder);
    std::fs::create_dir_all(&request.backup_dir).expect("backup folder");
    #[cfg(unix)]
    std::fs::set_permissions(&request.backup_dir, std::fs::Permissions::from_mode(0o777))
        .expect("world-readable backup folder");
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    backup(&plan, &FakeDocker::default()).expect("backup");

    #[cfg(windows)]
    {
        // Check actual SIDs, independent of translated account names.
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .env("BACKUP_ROOT", &request.backup_dir)
            // Started from PowerShell 7 it would look for its modules there.
            .env_remove("PSModulePath")
            .arg(r#"
                $ErrorActionPreference = 'Stop'
                $me = [Security.Principal.WindowsIdentity]::GetCurrent().User
                $items = @(Get-Item -LiteralPath $env:BACKUP_ROOT)
                $items += Get-ChildItem -LiteralPath $env:BACKUP_ROOT -Force -Recurse
                foreach ($item in $items) {
                    $acl = $item.GetAccessControl()
                    $rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
                    if (!$acl.AreAccessRulesProtected -or $rules.Count -ne 1 -or
                        $rules[0].IdentityReference.Value -ne $me.Value -or
                        $rules[0].AccessControlType -ne 'Allow') { throw $item.FullName }
                }
            "#)
            .output()
            .expect("inspect Windows permissions");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    let mut paths = vec![request.backup_dir.clone()];
    #[cfg(unix)]
    while let Some(path) = paths.pop() {
        let metadata = std::fs::metadata(&path).expect("metadata");
        let expected = if metadata.is_dir() { 0o700 } else { 0o600 };
        assert_eq!(
            metadata.permissions().mode() & 0o777,
            expected,
            "{} is readable by another local user",
            path.display()
        );
        if metadata.is_dir() {
            for entry in std::fs::read_dir(&path).expect("entries") {
                paths.push(entry.expect("entry").path());
            }
        }
    }
    std::fs::remove_dir_all(&folder).expect("the account can remove the private tree");
}

#[test]
fn staged_publication_flushes_the_whole_backup_before_rename() {
    let root = temp_folder("staging");
    let request = stack(&root);
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    let part = request.backup_dir.join(format!(".{}.part", plan.id()));
    crate::install::private_folder(&request.backup_dir).unwrap();
    crate::install::private_folder(&part).unwrap();
    std::fs::create_dir_all(part.join("files/nested")).unwrap();
    std::fs::write(part.join("files/nested/note"), "kept").unwrap();
    let taken = Backup {
        id: plan.id(),
        time: written_out(&plan.id()),
        tenant: TENANT.into(),
        version: None,
        bytes: 0,
        files: 0,
    };
    let held = || crate::private::hold(&part).unwrap();
    let missing = take::publish_staged(
        &part,
        &plan.folder,
        held(),
        taken.clone(),
        |_, _| Ok(()),
        take::sync_file,
    )
    .expect_err("a missing export stops the move");
    assert!(matches!(missing, Error::Plan(_)));
    assert!(!plan.folder.exists());
    std::fs::write(part.join("database.xlarge"), "rows").unwrap();
    let error = take::publish_staged(
        &part,
        &plan.folder,
        held(),
        taken.clone(),
        |_, _| Ok(()),
        |path| {
            if path.ends_with("note") {
                return Err(std::io::Error::other("flush failed"));
            }
            take::sync_file(path)
        },
    )
    .expect_err("a failed file flush stops the move");
    assert!(matches!(error, Error::Io { path, .. } if path.ends_with("note")));
    assert!(!plan.folder.exists());
    assert!(list(&request.backup_dir).unwrap().is_empty());

    #[cfg(windows)]
    {
        let note = part.join("files/nested/note");
        let mut permissions = note.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(note, permissions).unwrap();
    }
    let mut flushed = Vec::new();
    take::publish_staged(
        &part,
        &plan.folder,
        held(),
        taken,
        |folder, backup| {
            assert_eq!(folder, part);
            crate::erasure_move::save(folder, backup.clone(), |_| Ok("[[]]".into()))
        },
        |path| {
            assert!(!plan.folder.exists());
            flushed.push(path.strip_prefix(&part).unwrap().to_path_buf());
            take::sync_file(path)
        },
    )
    .expect("publish");
    flushed.sort();
    assert_eq!(
        flushed,
        [
            Path::new("backup.json"),
            Path::new(CHECKSUM_FILE),
            Path::new("database.xlarge"),
            Path::new("files/nested/note"),
            Path::new("platform-erasures.json"),
        ]
    );
    assert!(!part.exists());
    verify(&plan.folder).expect("the final checksum includes the ledger");
    #[cfg(windows)]
    assert!(
        plan.folder
            .join("files/nested/note")
            .metadata()
            .unwrap()
            .permissions()
            .readonly()
    );
    assert_eq!(
        std::fs::read(plan.folder.join("files/nested/note")).unwrap(),
        b"kept"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_compose_restore_reads_files_without_leaving_them_readable() {
    use std::os::unix::fs::PermissionsExt;

    let folder = temp_folder("restore-modes");
    let backup = folder.join("backup");
    std::fs::create_dir_all(&backup).expect("backup");
    let export = backup.join("database.xlarge");
    std::fs::write(&export, "rows").expect("export");
    restrict_tree(&folder).expect("private");
    with_server_read_access(&backup, || {
        for (path, expected) in [(&backup, 0o755), (&export, 0o644)] {
            assert_eq!(
                std::fs::metadata(path)
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                expected
            );
        }
        Ok(())
    })
    .expect("copy");
    for path in [&backup, &export] {
        let metadata = std::fs::metadata(path).expect("metadata");
        let expected = if metadata.is_dir() { 0o700 } else { 0o600 };
        assert_eq!(metadata.permissions().mode() & 0o777, expected);
    }
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn the_newest_are_kept_and_the_rest_go() {
    let folder = temp_folder("keep");
    let mut request = stack(&folder);
    request.keep = 3;
    let old = older_backups(&request, 3);
    let system = FakeSystem::default();
    let plan = BackupPlan::new(&request, &system).expect("plan");
    assert_eq!(plan.prune, vec![old[0].clone()], "the oldest goes");
    let taken = backup(&plan, &FakeDocker::default()).expect("backup");
    let listed = list(&request.backup_dir).expect("list");
    assert_eq!(listed.entries.len(), 3);
    assert_eq!(listed.entries[0].id, taken.id);
    assert!(listed.find(&old[0]).is_none());
    std::fs::remove_dir_all(&folder).ok();
}

/// The folder is not the one the plan saw: what was there is gone, and what is
/// removed is chosen from what is there once the folder is taken.
#[test]
fn what_is_pruned_is_chosen_after_the_folder_is_taken() {
    let folder = temp_folder("changes");
    let mut request = stack(&folder);
    request.keep = 3;
    let old = older_backups(&request, 2);
    let system = days_later(400);
    let newer = ["20270101T000000Z", "20270102T000000Z", "20270103T000000Z"];
    for id in newer {
        folder_that_says(&request, id, id);
    }
    let plan = BackupPlan::new(&request, &system).expect("plan");
    assert_eq!(plan.prune, [newer[0], &old[1], &old[0]]);
    for id in newer {
        std::fs::remove_dir_all(request.backup_dir.join(id)).expect("gone again");
    }
    backup(&plan, &FakeDocker::default()).expect("backup");
    assert!(old.iter().all(|id| request.backup_dir.join(id).is_dir()));

    // And the other way: more than the plan saw.
    let plan = BackupPlan::new(&request, &days_later(401)).expect("plan");
    assert_eq!(plan.prune, [old[0].clone()]);
    folder_that_says(&request, newer[0], newer[0]);
    backup(&plan, &FakeDocker::default()).expect("backup");
    assert!(old.iter().all(|id| !request.backup_dir.join(id).exists()));
    assert_eq!(list(&request.backup_dir).expect("list").entries.len(), 3);
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_folder_with_nothing_in_it_is_a_list_with_nothing_in_it() {
    let folder = temp_folder("empty");
    let listed = list(&folder.join("nowhere")).expect("list");
    assert!(listed.is_empty());
    std::fs::write(folder.join("stray.txt"), "not a backup").expect("file");
    std::fs::create_dir_all(folder.join("not-a-backup")).expect("folder");
    assert!(list(&folder).expect("list").is_empty());
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_docker_that_refuses_leaves_no_half_backup() {
    let folder = temp_folder("refused");
    let request = stack(&folder);
    let system = FakeSystem::default();
    let plan = BackupPlan::new(&request, &system).expect("plan");
    let docker = FakeDocker {
        refuse: Some("permission denied".into()),
        ..FakeDocker::default()
    };
    let error = backup(&plan, &docker).expect_err("refused");
    assert!(matches!(error, Error::Docker(_)));
    assert!(list(&request.backup_dir).expect("list").is_empty());
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_restore_takes_a_backup_of_the_stack_as_it_is_first() {
    let folder = temp_folder("restore");
    let request = stack(&folder);
    let system = FakeSystem {
        clock: at(2026)
            .checked_add(std::time::Duration::from_secs(86_400))
            .expect("a day"),
        ..FakeSystem::default()
    };
    let docker = FakeDocker::default();
    let old = older_backups(&request, 1);
    let plan = RestorePlan::new(&request, &old[0], &system).expect("plan");
    assert_eq!(plan.steps().len(), 5);
    let restored = restore(&plan, &docker, &system).expect("restore");

    assert_eq!(restored.from, old[0]);
    assert_eq!(restored.safety, moment(&system));
    assert!(restored.healthy());
    let listed = list(&request.backup_dir).expect("list");
    assert!(
        listed.find(&restored.safety).is_some(),
        "the safety backup is kept"
    );

    let execs = docker.execs.borrow();
    assert!(
        execs
            .iter()
            .any(|exec| exec.starts_with("xlarge-server", &["admin", "tenant", "import"])),
        "the export is replayed"
    );
    assert!(docker.ups.get() >= 1);
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_backup_that_is_not_there_cannot_be_restored() {
    let folder = temp_folder("unknown");
    let request = stack(&folder);
    let error = RestorePlan::new(&request, "20990101T000000Z", &FakeSystem::default())
        .expect_err("refused");
    assert!(matches!(error, Error::Plan(_)));
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_timer_is_written_and_turned_on_only_with_yes() {
    let folder = temp_folder("timer");
    let request = stack(&folder);
    let system = FakeSystem::default();
    let mut plan = SchedulePlan::new(&request, &system);
    plan.unit_dir = folder.join("systemd");
    plan.program = "/usr/local/bin/xlarge".into();

    let planned = schedule(&plan, &system, false).expect("written");
    assert_eq!(planned.kind, ScheduleKind::Systemd);
    assert!(!planned.enabled);
    assert_eq!(planned.files.len(), 2);
    for file in &planned.files {
        assert!(file.is_file(), "{} is written", file.display());
    }
    assert!(planned.text.contains(ON_CALENDAR));
    assert!(system.runs.borrow().is_empty(), "nothing was turned on");

    let on = schedule(&plan, &system, true).expect("enabled");
    assert!(on.enabled);
    let runs = system.runs.borrow();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].0, "systemctl");
    assert_eq!(runs[1].1, vec!["enable", "--now", "xlarge-backup.timer"]);
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn without_systemd_a_cron_line_is_printed() {
    let folder = temp_folder("cron");
    let request = stack(&folder);
    let system = FakeSystem {
        systemd: false,
        ..FakeSystem::default()
    };
    let mut plan = SchedulePlan::new(&request, &system);
    plan.unit_dir = folder.join("systemd");
    plan.program = "/usr/local/bin/xlarge".into();
    let printed = schedule(&plan, &system, true).expect("printed");
    assert_eq!(printed.kind, ScheduleKind::Cron);
    assert!(printed.files.is_empty());
    assert!(!printed.enabled);
    assert!(printed.text.starts_with(CRON_TIME));
    assert!(
        printed.text.contains("--backup-dir"),
        "it names the command"
    );
    assert!(printed.text.contains("/usr/local/bin/xlarge"));
    assert!(!plan.unit_dir.exists(), "a cron machine gets no units");
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_report_is_json_a_script_can_read() {
    let folder = temp_folder("json");
    let request = stack(&folder);
    let system = FakeSystem::default();
    let plan = BackupPlan::new(&request, &system).expect("plan");
    let taken = backup(&plan, &FakeDocker::default()).expect("backup");
    let value = serde_json::to_value(&taken).expect("json");
    assert_eq!(value["tenant"], TENANT);
    assert_eq!(value["version"], "0.1.0");
    assert!(value["bytes"].is_number());
    std::fs::remove_dir_all(&folder).ok();
}

/// A stack whose server holds a workspace, and the moment a day later.
fn lived_in(database: &str) -> FakeDocker {
    FakeDocker {
        workspace: RefCell::new(Some(WorkspaceBytes::new(
            database.as_bytes().to_vec(),
            BTreeMap::from([("note.txt".to_string(), b"file-alpha\n".to_vec())]),
        ))),
        ..FakeDocker::default()
    }
}

fn workspace(docker: &FakeDocker) -> RefMut<'_, WorkspaceBytes> {
    RefMut::map(docker.workspace.borrow_mut(), |slot| {
        slot.as_mut().expect("a workspace")
    })
}

fn days_later(days: u64) -> FakeSystem {
    FakeSystem {
        clock: at(2026)
            .checked_add(std::time::Duration::from_secs(days * 86_400))
            .expect("a day"),
        ..FakeSystem::default()
    }
}

fn ran(docker: &FakeDocker, word: &str) -> bool {
    docker
        .execs
        .borrow()
        .iter()
        .any(|exec| exec.command.iter().any(|got| got == word))
}

/// Spec 147: backup then restore brings a workspace back. The export and
/// the data file are changed after the backup, and the restore puts the
/// first bytes back. The safety copy keeps what was there in between.
#[test]
fn a_backup_then_a_restore_brings_the_workspace_back() {
    let folder = temp_folder("roundtrip");
    let request = stack(&folder);
    let docker = lived_in("workspace-alpha\n");
    let system = FakeSystem::default();
    let plan = BackupPlan::new(&request, &system).expect("plan");
    let taken = backup(&plan, &docker).expect("backup");
    let kept = request.backup_dir.join(&taken.id);
    assert_eq!(
        std::fs::read(kept.join("database.xlarge")).expect("export"),
        b"workspace-alpha\n"
    );
    assert_eq!(
        std::fs::read(kept.join("files").join("note.txt")).expect("file"),
        b"file-alpha\n"
    );

    workspace(&docker).database = b"workspace-beta\n".to_vec();
    workspace(&docker)
        .files
        .insert("note.txt".into(), b"file-beta\n".to_vec());

    let later = days_later(1);
    let restore_plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
    let restored = restore(&restore_plan, &docker, &later).expect("restore");
    assert_eq!(restored.from, taken.id);
    assert!(restored.healthy());
    assert_eq!(workspace(&docker).database, b"workspace-alpha\n");
    assert_eq!(workspace(&docker).files["note.txt"], b"file-alpha\n");
    assert!(!workspace(&docker).maintenance());
    let safety = request.backup_dir.join(&restored.safety);
    assert_eq!(
        std::fs::read(safety.join("database.xlarge")).expect("safety export"),
        b"workspace-beta\n"
    );
    assert_eq!(
        std::fs::read(safety.join("files").join("note.txt")).expect("safety file"),
        b"file-beta\n"
    );
    std::fs::remove_dir_all(&folder).ok();
}

/// A byte changed on the disk, and a takeout that was already cut short when
/// its backup was sealed. Neither costs anybody anything.
#[test]
fn a_backup_that_is_not_good_is_refused_before_anything_is_touched() {
    for (name, sealed_again) in [("corrupt", false), ("truncated", true)] {
        let folder = temp_folder(name);
        let request = stack(&folder);
        let docker = lived_in("workspace-alpha\n");
        let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
        let taken = backup(&plan, &docker).expect("backup");
        std::fs::write(plan.folder.join("database.xlarge"), "workspace-al").expect("cut");
        if sealed_again {
            seal(&plan.folder, taken.clone()).expect("seal");
        }
        workspace(&docker).database = b"workspace-beta\n".to_vec();

        let later = days_later(1);
        let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
        let _refused = restore(&plan, &docker, &later).expect_err("a bad backup is refused");
        assert!(!ran(&docker, "delete"), "{name}: the workspace was deleted");
        assert_eq!(workspace(&docker).database, b"workspace-beta\n", "{name}");
        assert!(!workspace(&docker).maintenance(), "{name}");
        assert!(
            !plan.safety.folder.exists(),
            "{name}: the server was paused"
        );
        std::fs::remove_dir_all(&folder).ok();
    }
}

/// Somebody writes the whole time, and the restore stops half way. Every row
/// the server took is there afterwards: none was taken between the copy and
/// the moment the copy went back.
#[test]
fn a_write_during_a_restore_is_refused_and_none_is_lost() {
    let folder = temp_folder("busy");
    let request = stack(&folder);
    let docker = lived_in("workspace-alpha\n");
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    let taken = backup(&plan, &docker).expect("backup");

    workspace(&docker).busy = true;
    workspace(&docker).failing_imports = 1;
    let later = days_later(1);
    let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
    let _stopped = restore(&plan, &docker, &later).expect_err("stopped half way");

    let now = workspace(&docker);
    let there = String::from_utf8_lossy(&now.database)
        .matches("a row")
        .count();
    assert!(now.written > 0, "nobody wrote, so this proved nothing");
    assert_eq!(there, now.written, "a row the server took was lost");
    drop(now);
    assert!(ran(&docker, "end-sessions"), "everybody is signed out");
    std::fs::remove_dir_all(&folder).ok();
}

/// A step before the swap fails, and turning maintenance off fails too.
/// The error names both, says the server still refuses writes, and names
/// the command that ends it.
#[test]
fn a_restore_that_cannot_leave_maintenance_says_both_failures() {
    struct Stuck {
        on: std::cell::Cell<bool>,
    }
    impl Stack for Stuck {
        fn tenant(&self, args: &[&str]) -> Result<String, Error> {
            Ok(match args.first().copied() {
                Some("list") => "acme                 active\n".into(),
                _ => String::new(),
            })
        }
        fn stage(&self, _export: &Path) -> Result<String, Error> {
            Ok(RESTORE_IN_CONTAINER.into())
        }
        fn maintenance(&self, on: bool) -> Result<(), Error> {
            if on {
                self.on.set(true);
                Ok(())
            } else {
                Err(Error::Docker("the container is gone".into()))
            }
        }
        fn back_up(&self, _plan: &BackupPlan) -> Result<Backup, Error> {
            Err(Error::Docker("the export could not be taken".into()))
        }
        fn copy_in(&self, _entry: &Path) -> Result<(), Error> {
            Ok(())
        }
        fn restart(&self) -> Result<StatusReport, Error> {
            unreachable!("a restore that never swapped must not restart")
        }
    }

    let folder = temp_folder("stuck");
    let request = stack(&folder);
    let old = older_backups(&request, 1);
    let plan = RestorePlan::new(&request, &old[0], &FakeSystem::default()).expect("plan");
    let stack = Stuck {
        on: std::cell::Cell::new(false),
    };
    let said = restore_stack(&plan, &stack)
        .expect_err("stopped before the swap")
        .to_string();
    assert!(said.contains("the export could not be taken"), "{said}");
    assert!(said.contains("the container is gone"), "{said}");
    assert!(said.contains("still refuses writes"), "{said}");
    assert!(
        said.contains(&format!("xlarge restore {} --yes", old[0])),
        "{said}"
    );
    assert!(stack.on.get(), "the test stack stopped refusing writes");
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_restore_that_stops_half_way_puts_the_safety_copy_back_by_itself() {
    let folder = temp_folder("half");
    let request = stack(&folder);
    let docker = lived_in("workspace-alpha\n");
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    let taken = backup(&plan, &docker).expect("backup");
    workspace(&docker).database = b"workspace-beta\n".to_vec();

    workspace(&docker).failing_imports = 1;
    let later = days_later(1);
    let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
    let error = restore(&plan, &docker, &later).expect_err("stopped half way");
    let said = error.to_string();
    assert!(said.contains(&plan.safety.id()), "{said}");
    assert!(said.contains("the database went away"), "{said}");
    assert_eq!(workspace(&docker).database, b"workspace-beta\n");
    assert!(!workspace(&docker).maintenance(), "people can work again");

    // The undo stops too: the copy is named, nobody writes into the half
    // workspace, and restoring that copy by hand still works.
    workspace(&docker).failing_imports = 2;
    let later = days_later(2);
    let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
    let said = restore(&plan, &docker, &later)
        .expect_err("both stopped")
        .to_string();
    assert!(said.contains(&format!("xlarge restore {}", plan.safety.id())));
    assert!(workspace(&docker).maintenance());
    let later = days_later(3);
    let by_hand = RestorePlan::new(&request, &plan.safety.id(), &later).expect("plan");
    restore(&by_hand, &docker, &later).expect("by hand");
    assert_eq!(workspace(&docker).database, b"workspace-beta\n");
    assert!(!workspace(&docker).maintenance());
    std::fs::remove_dir_all(&folder).ok();
}

/// The state every failed restore left behind before 2026-12-04: the
/// workspace is deleted, so there is nothing to copy first.
#[test]
fn a_workspace_that_is_already_deleted_is_put_back() {
    let folder = temp_folder("gone");
    let request = stack(&folder);
    let docker = lived_in("workspace-alpha\n");
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    let taken = backup(&plan, &docker).expect("backup");
    workspace(&docker).database.clear();
    workspace(&docker).deleted = true;
    let later = days_later(1);
    let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
    restore(&plan, &docker, &later).expect("restore");
    assert_eq!(workspace(&docker).database, b"workspace-alpha\n");
    std::fs::remove_dir_all(&folder).ok();
}

/// The copy taken first pushes the oldest backup out, and the oldest may be
/// the one being restored.
#[test]
fn restoring_the_oldest_backup_does_not_delete_it() {
    let folder = temp_folder("oldest");
    let mut request = stack(&folder);
    request.keep = 3;
    let old = older_backups(&request, 3);
    let plan = RestorePlan::new(&request, &old[0], &FakeSystem::default()).expect("plan");
    assert!(plan.safety.prune.is_empty(), "{:?}", plan.safety.prune);
    restore(&plan, &FakeDocker::default(), &FakeSystem::default()).expect("restore");
    assert!(old.iter().all(|id| request.backup_dir.join(id).is_dir()));
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_name_is_a_moment_digit_for_digit() {
    for name in ["20260601T120000Z", "20240229T235959Z"] {
        assert!(is_name(name), "{name}");
    }
    for name in [
        "",
        "20260601",
        "20260601T120000",
        "20260601t120000z",
        "20260601T120000Z ",
        "2026061T120000Z",
        "+20260601T120000Z",
        "20261301T120000Z",
        "20260229T120000Z",
        "20260601T120000Z/..",
        "../20260601T120000Z",
        ".20260601T120000Z.part",
        "database.xlarge",
    ] {
        assert!(!is_name(name), "{name}");
    }
}

#[test]
fn only_the_names_this_tool_gives_are_its_own() {
    for name in [
        "20260601T120000Z",
        ".20260601T120000Z.part",
        ".20260601t120000z.PART",
        ".verify-20260601T120000Z",
        ".restoring",
        ".Restoring",
        ".restoring.part",
        ".rollback-check",
        ".rollback-check.xlarge",
        ".rollback-check.xlarge.part",
    ] {
        assert!(is_own(name), "{name}");
    }
    for name in [
        "",
        ".",
        "photos",
        "System Volume Information",
        "$RECYCLE.BIN",
        "lost+found",
        ".DS_Store",
        ".Trashes",
        ".part",
        ".photos.part",
        ".verify-",
        "20260601T120000Z.txt",
        "20260601t120000z",
        "20260601T120000Z.part",
        "backup.json",
    ] {
        assert!(!is_own(name), "{name}");
    }
}

/// A record that is there and cannot be read is said to be that. Nobody has
/// called the backup somebody else's, and nothing removes it.
#[test]
fn a_record_that_cannot_be_read_is_called_that() {
    let root = temp_folder("unreadable");
    let mut request = stack(&root);
    request.keep = 1;
    let old = older_backups(&request, 1);
    let broken = "20260401T033000Z";
    let folder = folder_that_says(&request, broken, broken);
    for text in ["", "{\"id\": \"202604", "\u{0}\u{0}"] {
        std::fs::write(folder.join("backup.json"), text).expect("record");
        let listed = list(&request.backup_dir).expect("list");
        assert_eq!(listed.entries.len(), 1);
        assert!(listed.left_alone.is_empty());
        assert_eq!(listed.unreadable_names().as_deref(), Some(broken));
        for error in [
            RestorePlan::new(&request, broken, &FakeSystem::default()).expect_err("restore"),
            verify(&folder).expect_err("verify"),
        ] {
            assert!(error.to_string().contains("cannot be read"), "{error}");
        }
    }
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    backup(&plan, &FakeDocker::default()).expect("backup");
    assert!(folder.join("database.xlarge").is_file());
    assert!(!request.backup_dir.join(&old[0]).exists());
    std::fs::remove_dir_all(&root).ok();
}

/// The record is replaced in one step: a write that stops leaves the old one.
#[test]
fn a_record_is_there_whenever_its_writing_stops() {
    let root = temp_folder("record");
    let request = stack(&root);
    let id = older_backups(&request, 1).remove(0);
    let folder = request.backup_dir.join(&id);
    let there = list(&request.backup_dir).expect("list").entries.remove(0);
    let changed = Backup {
        tenant: "another".into(),
        ..there.clone()
    };
    let beside = folder.join("backup.json.part");
    std::fs::create_dir(&beside).expect("in the way");
    let _ = take::write_metadata(&folder, &changed).expect_err("stopped");
    assert_eq!(list(&request.backup_dir).expect("list").entries, [there]);
    std::fs::remove_dir(&beside).expect("out of the way");
    std::fs::write(&beside, "half a rec").expect("left by a crash");
    take::write_metadata(&folder, &changed).expect("written");
    assert_eq!(list(&request.backup_dir).expect("list").entries, [changed]);
    assert!(!beside.exists());
    std::fs::remove_dir_all(&root).ok();
}

/// A folder somebody keeps other things in, the way the top of a disk is: it
/// and they stay as they are, each backup in it is private, and list, backup,
/// restore and prune work.
#[cfg(unix)]
#[test]
fn a_shared_folder_stays_open_and_the_backups_in_it_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| path.metadata().expect("metadata").permissions().mode() & 0o7777;
    let set = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("mode");
    };
    for shared in [0o755, 0o1777] {
        let root = temp_folder(&format!("shared-{shared:o}"));
        let mut request = stack(&root);
        request.keep = 2;
        let old = older_backups(&request, 2);
        let theirs = request.backup_dir.join("photos");
        std::fs::create_dir(&theirs).expect("theirs");
        std::fs::write(theirs.join("one"), "theirs").expect("theirs");
        std::os::unix::fs::symlink(&root, request.backup_dir.join("elsewhere")).expect("link");
        set(&theirs, 0o755);
        set(&request.backup_dir.join(&old[1]), 0o755);
        set(&request.backup_dir, shared);

        let docker = lived_in("workspace-alpha\n");
        let system = FakeSystem::default();
        let plan = BackupPlan::new(&request, &system).expect("plan");
        let taken = backup(&plan, &docker).expect("backup");
        assert!(!request.backup_dir.join(&old[0]).exists(), "pruned");
        let later = days_later(1);
        let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
        let restored = restore(&plan, &docker, &later).expect("restore");

        assert_eq!(mode(&request.backup_dir), shared);
        assert_eq!(mode(&theirs), 0o755);
        assert_eq!(std::fs::read(theirs.join("one")).expect("one"), b"theirs");
        let listed = list(&request.backup_dir).expect("list");
        let ids: Vec<&str> = listed.entries.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, [&restored.safety, &taken.id]);
        assert_eq!(listed.left_alone, ["elsewhere", "photos"]);
        for id in ids {
            assert_eq!(mode(&request.backup_dir.join(id)), 0o700, "{id}");
        }
        std::fs::remove_dir_all(&root).ok();
    }
}

/// A folder every account may add to is never closed around what others put in
/// it, and only a backup's own mode is changed: not a link's target, and not a
/// file that has another name elsewhere.
#[cfg(unix)]
#[test]
fn a_folder_everybody_adds_to_stays_open_and_no_link_is_followed() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| path.metadata().expect("metadata").permissions().mode() & 0o7777;
    let set = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("mode");
    };
    let root = temp_folder("everybody");
    let request = stack(&root);
    let old = older_backups(&request, 1);
    let dir = &request.backup_dir;
    let (target, file) = (root.join("target"), root.join("file"));
    std::fs::create_dir(&target).expect("target");
    std::fs::write(&file, "kept").expect("file");
    std::os::unix::fs::symlink(&target, dir.join("20200101T000000Z")).expect("link");
    std::fs::hard_link(&file, dir.join(".rollback-check.xlarge")).expect("second name");
    for path in [&target, &dir.join(&old[0])] {
        set(path, 0o755);
    }
    set(&file, 0o644);
    set(dir, 0o1777);
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    backup(&plan, &FakeDocker::default()).expect("backup");
    assert_eq!(mode(dir), 0o1777);
    assert_eq!(mode(&dir.join(&old[0])), 0o700);
    assert_eq!((mode(&target), mode(&file)), (0o755, 0o644));
    std::fs::remove_dir_all(&root).ok();
}

/// An old backup is removed only once the new one is in its place.
#[test]
fn a_backup_that_does_not_get_into_place_removes_no_older_one() {
    let root = temp_folder("in-place");
    let mut request = stack(&root);
    request.keep = 1;
    let old = older_backups(&request, 1);
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    assert_eq!(plan.prune, old);
    let part = request.backup_dir.join(format!(".{}.part", plan.id()));
    let write = || {
        let held = take::start(&part).expect("start");
        std::fs::create_dir(part.join("files")).expect("files");
        std::fs::write(part.join("database.xlarge"), "rows").expect("export");
        let taken = Backup {
            id: plan.id(),
            time: written_out(&plan.id()),
            tenant: TENANT.into(),
            version: None,
            bytes: 0,
            files: 0,
        };
        (held, Ok(taken))
    };
    let (held, taken) = write();
    let error = take::publish(&plan, &part, held, taken, |folder, _| {
        assert_eq!(folder, part);
        Err(Error::Plan("stopped".into()))
    })
    .expect_err("stopped");
    assert!(matches!(error, Error::Plan(_)), "{error}");
    assert!(!part.exists() && !plan.folder.exists());
    assert!(request.backup_dir.join(&old[0]).is_dir());
    let (held, taken) = write();
    take::publish(&plan, &part, held, taken, |_, _| Ok(())).expect("published");
    verify(&plan.folder).expect("whole");
    assert!(!request.backup_dir.join(&old[0]).exists());
    std::fs::remove_dir_all(&root).ok();
}

/// Where others may rename what is in a shared folder, nothing keeps a backup
/// in its place. One that holds backups alone is closed instead.
#[cfg(unix)]
#[test]
fn a_shared_folder_where_others_can_move_the_backups_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_folder("moved");
    let request = stack(&root);
    older_backups(&request, 1);
    let dir = &request.backup_dir;
    let mode = || dir.metadata().expect("metadata").permissions().mode() & 0o7777;
    std::fs::write(dir.join("note.txt"), "theirs").expect("theirs");
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o777)).expect("mode");
    let error = BackupPlan::new(&request, &FakeSystem::default()).expect_err("refused");
    assert!(
        matches!(&error, Error::Folder { path, code }
            if path == dir && *code == "harbor.error.folder.shared"),
        "{error}"
    );
    assert_eq!(mode(), 0o777, "nothing was changed");
    std::fs::remove_file(dir.join("note.txt")).expect("moved away");
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    backup(&plan, &FakeDocker::default()).expect("backup");
    assert_eq!(mode(), 0o700);
    std::fs::remove_dir_all(&root).ok();
}

/// A folder called `name` that would pass for a backup by its files, with a
/// record that calls itself `id`.
fn folder_that_says(request: &BackupRequest, name: &str, id: &str) -> PathBuf {
    let folder = request.backup_dir.join(name);
    std::fs::create_dir_all(folder.join("files")).expect("folder");
    std::fs::write(folder.join("database.xlarge"), "rows").expect("export");
    let record = Backup {
        id: id.into(),
        time: id.into(),
        version: Some("0.1.0".into()),
        tenant: TENANT.into(),
        bytes: 4,
        files: 2,
    };
    seal(&folder, record).expect("seal");
    folder
}

#[test]
fn a_backup_is_one_by_its_folder_and_the_rest_is_left_alone() {
    let root = temp_folder("by-folder");
    let mut request = stack(&root);
    request.keep = 2;
    let old = older_backups(&request, 2);
    let beside = root.join("beside");
    std::fs::create_dir_all(&beside).expect("beside");
    std::fs::write(beside.join("kept"), "kept").expect("kept");
    let absolute = beside.display().to_string();
    let odd = [
        ("20990101T000000Z", "20990102T000000Z"),
        ("20990103T000000Z", "../beside"),
        ("20990104T000000Z", absolute.as_str()),
        ("photos", "photos"),
        ("zz-named", old[0].as_str()),
    ];
    for (name, id) in odd {
        folder_that_says(&request, name, id);
    }
    std::fs::create_dir(request.backup_dir.join("20990105T000000Z")).expect("no record");
    std::fs::write(request.backup_dir.join("note.txt"), "a file").expect("file");
    #[cfg(unix)]
    {
        let elsewhere = folder_that_says(&request, "../20990106T000000Z", "20990106T000000Z");
        std::os::unix::fs::symlink(elsewhere, request.backup_dir.join("20990106T000000Z"))
            .expect("link");
    }

    let listed = list(&request.backup_dir).expect("list");
    let ids: Vec<&str> = listed.entries.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, [&old[1], &old[0]]);
    let mut left = vec![
        "20990101T000000Z",
        "20990103T000000Z",
        "20990104T000000Z",
        "20990105T000000Z",
    ];
    if cfg!(unix) {
        left.push("20990106T000000Z");
    }
    left.extend(["photos", "zz-named"]);
    assert_eq!(listed.left_alone, left);
    let said = listed.left_alone_names().expect("names");
    assert!(said.starts_with("20990101T000000Z, "), "{said}");
    assert!(said.ends_with(&format!("… ({})", left.len())), "{said}");

    // None of them can be asked for, by the folder's name or by the record's.
    for (name, id) in odd {
        for asked in [name, id] {
            if !old.iter().any(|real| real == asked) {
                let error = RestorePlan::new(&request, asked, &FakeSystem::default())
                    .expect_err("not a backup");
                assert!(error.to_string().contains("no backup called"), "{error}");
            }
        }
        let error = verify(&request.backup_dir.join(name)).expect_err("not a backup");
        assert!(error.to_string().contains("is not a backup"), "{error}");
    }

    // None of them counts: two are kept, the new one and the newest real one.
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    assert_eq!(plan.prune, [old[0].clone()]);
    backup(&plan, &FakeDocker::default()).expect("backup");
    let after = list(&request.backup_dir).expect("list");
    assert_eq!(after.entries.len(), 2);
    assert_eq!(after.left_alone, left);
    assert!(!request.backup_dir.join(&old[0]).exists());
    assert_eq!(std::fs::read(beside.join("kept")).expect("kept"), b"kept");
    std::fs::remove_dir_all(&root).ok();
}

/// An update keeps the names to remove in its journal, which is a file.
#[test]
fn what_is_pruned_is_found_in_the_folder_and_not_made_from_a_name() {
    let root = temp_folder("prune-names");
    let request = stack(&root);
    let old = older_backups(&request, 1);
    let beside = folder_that_says(&request, "../20990101T000000Z", "20990101T000000Z");
    let odd = folder_that_says(&request, "photos", "photos");
    let mut plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    plan.prune = vec![
        beside.display().to_string(),
        "../20990101T000000Z".into(),
        "20990101T000000Z".into(),
        "photos".into(),
        String::new(),
        ".".into(),
    ];
    backup(&plan, &FakeDocker::default()).expect("backup");
    assert!(beside.join("database.xlarge").is_file());
    assert!(odd.join("database.xlarge").is_file());
    assert_eq!(list(&request.backup_dir).expect("list").entries.len(), 2);
    plan.prune = old.clone();
    take::remove(&request.backup_dir, &plan.prune).expect("a real one goes");
    assert!(!request.backup_dir.join(&old[0]).exists());
    std::fs::remove_dir_all(&root).ok();
}

/// Byte for byte what an earlier version left: the record, and the checksum it
/// counted. It is listed, restored and, when its turn comes, removed.
#[test]
fn a_backup_an_earlier_version_made_is_still_one() {
    let root = temp_folder("earlier");
    let mut request = stack(&root);
    let id = "20260401T033000Z";
    let folder = request.backup_dir.join(id);
    std::fs::create_dir_all(folder.join("files")).expect("folder");
    std::fs::write(folder.join("files/note.txt"), "kept").expect("note");
    std::fs::write(folder.join("database.xlarge"), "rows").expect("export");
    std::fs::write(
        folder.join("backup.json"),
        r#"{
  "id": "20260401T033000Z",
  "time": "20260401T033000Z",
  "version": "0.1.0",
  "tenant": "acme",
  "bytes": 141,
  "files": 3
}
"#,
    )
    .expect("record");
    std::fs::write(
        folder.join("checksum"),
        "d3095c7e574a825704a88b830f47a94a0490ed38e7829431f53cde4fc13cb5b6 3\n",
    )
    .expect("checksum");

    let listed = list(&request.backup_dir).expect("list");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].id, id);
    assert!(listed.left_alone.is_empty());
    // The checksum covers the names, and these were written with a slash.
    #[cfg(not(windows))]
    {
        verify(&folder).expect("its checksum still holds");
        let plan = RestorePlan::new(&request, id, &FakeSystem::default()).expect("plan");
        let restored = restore(&plan, &FakeDocker::default(), &FakeSystem::default());
        assert_eq!(restored.expect("restore").from, id);
    }
    request.keep = 1;
    let plan = BackupPlan::new(&request, &days_later(1)).expect("plan");
    assert!(plan.prune.contains(&id.to_string()));
    backup(&plan, &FakeDocker::default()).expect("backup");
    assert!(!folder.exists());
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn an_unfinished_restore_goes_on_only_with_a_backup_of_this_folder() {
    let root = temp_folder("marker");
    let request = stack(&root);
    let docker = lived_in("workspace-alpha\n");
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    let taken = backup(&plan, &docker).expect("backup");
    folder_that_says(&request, "../20990101T000000Z", "20990101T000000Z");
    workspace(&docker).database.clear();
    workspace(&docker).deleted = true;
    let marker = request.backup_dir.join(".restoring");
    let later = days_later(1);
    let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
    for named in ["../20990101T000000Z", "20990101T000000Z", ""] {
        std::fs::write(&marker, named).expect("marker");
        let said = restore(&plan, &docker, &later)
            .expect_err("names no backup here")
            .to_string();
        assert!(said.contains(".restoring names no backup"), "{said}");
        assert!(workspace(&docker).deleted, "nothing was changed");
        assert!(!workspace(&docker).maintenance());
    }
    std::fs::write(&marker, &taken.id).expect("marker");
    restore(&plan, &docker, &later).expect("restore");
    assert_eq!(workspace(&docker).database, b"workspace-alpha\n");
    std::fs::remove_dir_all(&root).ok();
}

/// Longer than the 260 characters Windows gives a path without its prefix.
#[test]
fn a_backup_folder_with_a_long_path_is_written_listed_and_restored() {
    let root = temp_folder("long");
    let mut request = stack(&root);
    while request.backup_dir.as_os_str().len() < 320 {
        request.backup_dir.push("a-name-of-thirty-characters-xx");
    }
    let docker = lived_in("workspace-alpha\n");
    let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
    let taken = backup(&plan, &docker).expect("backup");
    assert_eq!(list(&request.backup_dir).expect("list").entries.len(), 1);
    let later = days_later(1);
    let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
    restore(&plan, &docker, &later).expect("restore");
    assert_eq!(list(&request.backup_dir).expect("list").entries.len(), 2);
    std::fs::remove_dir_all(&root).expect("clean up");
}
