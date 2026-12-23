mod tests {
    use super::super::*;

    #[test]
    fn a_good_release_is_signed_read_and_pulled_by_digest() {
        let (request, _key, folder) = prepared("good", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        assert_eq!(plan.from.version, "0.1.0");
        assert_eq!(plan.to.version, "0.2.0");
        assert_eq!(plan.steps().len(), 8);
        assert!(
            plan.compose_after.contains(&format!(
                "ghcr.io/example/xlarge-server@sha256:{}",
                "e".repeat(64)
            )),
            "the new digest is in the compose file"
        );
        assert!(plan.compose_after.contains("for Yerly XL 0.2.0."));

        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(!updated.rolled_back);
        assert!(updated.healthy());
        assert_eq!(updated.from, "0.1.0");
        assert_eq!(updated.to, "0.2.0");
        assert_eq!(docker.pulls.get(), 1);
        assert_eq!(docker.ups.get(), 1);
        assert!(folder.join("backups").join(&updated.backup).is_dir());
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"d".repeat(64)),
            "compose.yml now names the release"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.2.0");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_release_that_does_not_come_up_is_rolled_back_and_says_so() {
        let (request, _key, folder) = prepared("rollback", false);
        let system = FakeSystem::default();
        let docker = FakeDocker {
            unhealthy_ups: 1,
            ..FakeDocker::default()
        };
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.rolled_back);
        assert!(!updated.healthy());
        assert!(updated.health.all_healthy(), "the old version came back");
        let detail = updated.detail.as_deref().unwrap_or("");
        assert!(
            detail.contains("not healthy: server"),
            "the service that did not come up is named: {detail}"
        );
        assert!(
            detail.contains("xlarge logs server"),
            "the log is named: {detail}"
        );
        assert_eq!(docker.pulls.get(), 1, "the old images were kept");
        assert_eq!(docker.stops.get(), 1, "the new version was stopped");
        assert_eq!(docker.ups.get(), 2);
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"b".repeat(64)),
            "the old digest is back in the compose file"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0", "the old release is named again");
        assert!(folder.join("backups").join(&updated.backup).is_dir());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_release_that_fails_its_health_check_leaves_the_data_as_it_was_before_the_update() {
        use std::cell::RefCell;
        use std::collections::BTreeMap;
        let (request, _key, folder) = prepared("data", false);
        let system = FakeSystem::default();
        let docker = FakeDocker {
            unhealthy_ups: 1,
            workspace: RefCell::new(Some(crate::fake::WorkspaceBytes::new(
                b"rows-before\n".to_vec(),
                BTreeMap::from([("note.txt".into(), b"file-before\n".to_vec())]),
            ))),
            ..FakeDocker::default()
        };
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.rolled_back);
        let workspace = docker.workspace.borrow();
        let workspace = workspace.as_ref().expect("workspace");
        assert_eq!(workspace.database.as_slice(), b"rows-before\n");
        assert_eq!(
            workspace.files.get("note.txt").map(Vec::as_slice),
            Some(b"file-before\n".as_slice())
        );
        let execs = docker.execs.borrow();
        assert!(
            execs[0].starts_with("touch", &["/srv/xlarge/files/maintenance"]),
            "maintenance is on before the backup: {:?}",
            execs[0]
        );
        assert!(
            execs
                .iter()
                .any(|exec| exec.starts_with("xlarge-server", &["admin", "tenant", "export"])),
            "the backup is the server's own export"
        );
        assert!(
            execs
                .iter()
                .any(|exec| exec.starts_with("rm", &["-f", "/srv/xlarge/files/maintenance"])),
            "maintenance goes off after the old version is healthy"
        );
        let touch = execs
            .iter()
            .position(|exec| exec.starts_with("touch", &[]))
            .expect("touch");
        let export = execs
            .iter()
            .position(|exec| exec.command.iter().any(|word| word == "export"))
            .expect("export");
        assert!(touch < export, "maintenance is on before the backup");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// Spec: an existing 3.x store reaches SurrealDB 4.1 one way. The backup is
    /// the old server's export on the old SurrealDB, the new release opens a
    /// new store, and the backup is imported into it. The 3.x store is never
    /// opened by 4.1.
    #[test]
    fn a_move_to_surrealdb_4_backs_up_on_3x_and_imports_into_a_new_store() {
        let (request, _key, folder) = prepared_with("move", false, Some("4.1.4"));
        let system = FakeSystem::default();
        let docker = on_3x(b"rows-before\n");
        let path = request.install_dir.join("compose.yml");
        let legacy = std::fs::read_to_string(&path)
            .expect("compose")
            .replace("service_started", "service_healthy");
        std::fs::write(path, legacy).expect("legacy compose");
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        assert!(
            plan.compose_after
                .contains("server:\n        condition: service_started")
        );
        assert!(plan.moves_store);
        assert!(
            plan.steps()
                .iter()
                .any(|step| step.contains("on SurrealDB 3.3.5")),
            "{:?}",
            plan.steps()
        );
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.healthy(), "{updated:?}");

        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        #[cfg(target_os = "linux")]
        assert_eq!(compose.matches("group_add:").count(), 3);
        assert!(
            compose.contains("surrealkv:///home/nonroot/xlarge-v4.db"),
            "{compose}"
        );
        assert!(
            !compose.contains("surrealkv:///home/nonroot/xlarge.db"),
            "{compose}"
        );
        let workspace = docker.workspace.borrow();
        assert_eq!(
            workspace.as_ref().expect("workspace").database.as_slice(),
            b"rows-before\n",
            "the 4.1 store holds what the 3.x store held"
        );
        assert_eq!(
            docker
                .stores
                .borrow()
                .get(&crate::manifest::compose_store("3.3.5")),
            Some(&(b"rows-before\n".to_vec(), false)),
            "the 3.x store is kept as it was"
        );
        let execs = docker.execs.borrow();
        let exports = position(&execs, "export");
        let imports = position(&execs, "import");
        assert_eq!(exports.len(), 1, "{execs:?}");
        assert_eq!(imports.len(), 1, "{execs:?}");
        assert!(exports[0] < imports[0], "the backup comes first");
        assert_eq!(docker.ups.get(), 1, "one start, on the new store");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A move that fails, here in the import, starts the old release again on
    /// the 3.x store as it was: nothing is restored over it, so the only
    /// writes it ever saw are its own.
    #[test]
    fn a_failed_move_starts_the_old_release_on_the_untouched_3x_store() {
        let (request, _key, folder) = prepared_with("move-fails", false, Some("4.1.4"));
        let system = FakeSystem::default();
        let docker = on_3x(b"rows-before\n");
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .expect("workspace")
            .failing_imports = 1;
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.rolled_back);
        assert!(updated.health.all_healthy(), "the old version came back");
        let detail = updated.detail.as_deref().unwrap_or("");
        assert!(detail.contains("SurrealDB 4.1.4"), "{detail}");

        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains("surrealkv:///home/nonroot/xlarge.db"),
            "{compose}"
        );
        assert!(
            compose.contains(&"b".repeat(64)),
            "the old server is named again"
        );
        let workspace = docker.workspace.borrow();
        assert_eq!(
            workspace.as_ref().expect("workspace").database.as_slice(),
            b"rows-before\n",
            "the old release runs on the 3.x store as it was"
        );
        assert_eq!(
            docker
                .stores
                .borrow()
                .get(&crate::manifest::compose_store("4.1.4"))
                .map(|(rows, _)| rows.as_slice()),
            Some(b"half".as_slice()),
            "the half import stayed in the new store"
        );
        let execs = docker.execs.borrow();
        assert_eq!(
            position(&execs, "import").len(),
            1,
            "nothing restored over it: {execs:?}"
        );
        assert!(
            execs
                .iter()
                .any(|exec| exec.starts_with("rm", &["-f", "/srv/xlarge/files/maintenance"])),
            "maintenance goes off once the old version is healthy"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A move killed after its import is rolled back by the next run, on the
    /// 3.x store, without the backup restored over it.
    #[test]
    fn a_move_killed_before_it_was_healthy_is_rolled_back_onto_the_3x_store() {
        let (request, _key, folder) = prepared_with("move-killed", false, Some("4.1.4"));
        let system = FakeSystem::default();
        let docker = on_3x(b"rows-before\n");
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(None, Some("carry"));
        let stopped = update(&plan, &docker, &system, HealthCheck::at_once());
        set_halt(None, None);
        assert!(stopped.is_err(), "the update was killed");
        let updated = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("resume")
        .expect("an open journal");
        assert!(updated.rolled_back);
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains("surrealkv:///home/nonroot/xlarge.db"),
            "{compose}"
        );
        let workspace = docker.workspace.borrow();
        assert_eq!(
            workspace.as_ref().expect("workspace").database.as_slice(),
            b"rows-before\n"
        );
        assert_eq!(position(&docker.execs.borrow(), "import").len(), 1);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_move_checks_the_platform_ledger_before_opening_the_new_store() {
        let (request, _, folder) = prepared_with("ledger", false, Some("4.1.4"));
        let system = FakeSystem::default();
        let mut docker = on_3x(b"before\n");
        docker.lose_erasures = true;
        let plan = UpdatePlan::new(&request, &system).unwrap();
        let result = update(&plan, &docker, &system, HealthCheck::at_once()).unwrap();
        assert!(result.rolled_back);
        assert!(
            result
                .detail
                .as_ref()
                .unwrap()
                .contains("erasure records differ"),
            "{result:?}"
        );
        assert_eq!(
            docker.workspace.borrow().as_ref().unwrap().database,
            b"before\n"
        );
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn a_move_cannot_leave_a_late_commit_on_the_old_store() {
        let (request, _, folder) = prepared_with("late", false, Some("4.1.4"));
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let plan = UpdatePlan::new(&request, &system).unwrap();
        set_halt(None, Some("backup"));
        let stopped = update(&plan, &docker, &system, HealthCheck::at_once());
        set_halt(None, None);
        assert!(stopped.is_err());
        // Even if the old release was started again during the interruption,
        // a resumed move may never install the stale snapshot.
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .unwrap()
            .database
            .extend_from_slice(b"late\n");
        let result = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        );
        assert!(result.unwrap().unwrap().healthy());
        assert_eq!(
            docker.workspace.borrow().as_ref().unwrap().database,
            b"before\nlate\n"
        );
        std::fs::remove_dir_all(folder).ok();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_move_checks_legacy_mounts_before_maintenance() {
        let (request, _, folder) = prepared_with("mounts", false, Some("4.1.4"));
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let plan = UpdatePlan::new(&request, &system).unwrap();
        let secrets = request.install_dir.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        crate::install::write(&secrets.join("namespace.surql"), "private", true).unwrap();
        std::fs::remove_file(secrets.join("admin_password")).unwrap();
        let result = update(&plan, &docker, &system, HealthCheck::at_once());
        assert!(result.is_err(), "missing server mounts must be refused");
        assert!(docker.execs.borrow().is_empty());
        assert_eq!(docker.stops.get(), 0);
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn a_bad_backup_is_refused_before_any_image_changes() {
        let (request, _key, folder) = prepared("checksum", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(None, Some("backup"));
        let error = update(&plan, &docker, &system, HealthCheck::at_once()).expect_err("halted");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        set_halt(None, None);
        let journal =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        let value: serde_json::Value = serde_json::from_str(&journal).expect("json");
        let backup = value["backup_folder"].as_str().expect("folder");
        let mut bytes =
            std::fs::read(PathBuf::from(backup).join("database.xlarge")).expect("export");
        bytes.push(b'x');
        std::fs::write(PathBuf::from(backup).join("database.xlarge"), bytes).expect("tamper");
        let error = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect_err("the checksum does not match");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        assert_eq!(docker.pulls.get(), 0, "no image was pulled");
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"b".repeat(64)),
            "the old digest is untouched"
        );
        let closed =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        assert!(closed.contains("\"open\": false"));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_killed_update_is_resumed_from_the_journal() {
        let (request, _key, folder) = prepared("killed", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(Some("swap"), None);
        let error = update(&plan, &docker, &system, HealthCheck::at_once()).expect_err("killed");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        set_halt(None, None);
        let journal =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        assert!(journal.contains("\"name\": \"swap\""));
        assert!(
            journal.contains("\"done\": false"),
            "the step was written before it ran: {journal}"
        );
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"b".repeat(64)),
            "swap had not been marked done"
        );
        let updated = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("resumed")
        .expect("an open journal");
        assert!(
            updated.rolled_back,
            "an image step had started, so it rolls back"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0");
        let closed =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        assert!(closed.contains("\"open\": false"));
        assert!(
            resume(
                &request.install_dir,
                &docker,
                &system,
                HealthCheck::at_once()
            )
            .expect("quiet")
            .is_none(),
            "a closed journal is not run again"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_killed_update_that_was_already_healthy_is_finished() {
        let (request, _key, folder) = prepared("finish", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(None, Some("health"));
        let error = update(&plan, &docker, &system, HealthCheck::at_once()).expect_err("killed");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        set_halt(None, None);
        assert_eq!(docker.stops.get(), 0, "it is not rolled back");
        let updated = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("resumed")
        .expect("open");
        assert!(!updated.rolled_back);
        assert!(updated.healthy());
        assert_eq!(docker.pulls.get(), 1, "the release was not pulled again");
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.2.0");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn compose_rollback_recovers_erasures_before_reopening() {
        let (request, _, folder) = prepared_with("rollback-ledger", false, Some("4.1.4"));
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let copies = vec![serde_json::json!({"tenant":"acme","entry":"one","number":1})];
        docker.ledger.rows.replace(copies.clone());
        let plan = UpdatePlan::new(&request, &system).unwrap();
        let check = HealthCheck::at_once();
        update(&plan, &docker, &system, check).expect("move");
        docker.stores.borrow_mut().clear();
        docker.ledger.rows.borrow_mut().clear();
        docker.ledger.discard.set(true);
        let hand = RollbackRequest {
            install_dir: request.install_dir.clone(),
            backup_dir: request.backup_dir.clone(),
            id: None,
        };
        let failure = rollback(&hand, &docker, &system, check).expect_err("missing ledger");
        assert!(failure.to_string().contains("erasure"), "{failure}");
        assert!(docker.workspace.borrow().as_ref().unwrap().maintenance());
        let count = docker.execs.borrow().len();
        docker.ledger.discard.set(false);
        rollback(&hand, &docker, &system, check).expect("resume");
        assert!(position(&docker.execs.borrow()[count..], "import").is_empty());
        assert_eq!(*docker.ledger.rows.borrow(), copies);
        assert!(!docker.workspace.borrow().as_ref().unwrap().maintenance());
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn compose_rollback_guards_the_old_stack_and_never_replays_a_returned_import() {
        for command in ["update", "rollback"] {
            let (request, _key, _folder) =
                prepared_with(&format!("guard-{command}"), false, Some("4.1.4"));
            let system = FakeSystem::default();
            let docker = on_3x(b"before\n");
            let plan = UpdatePlan::new(&request, &system).expect("plan");
            let check = HealthCheck::at_once();
            update(&plan, &docker, &system, check).expect("move");
            let hand = RollbackRequest {
                install_dir: request.install_dir.clone(),
                backup_dir: request.backup_dir.clone(),
                id: None,
            };
            set_halt(Some("restore"), None);
            let _ = rollback(&hand, &docker, &system, check).expect_err("before restore");
            set_halt(None, None);
            assert!(docker.workspace.borrow().as_ref().unwrap().maintenance());
            set_halt(None, Some("restore_applied"));
            let _ = rollback(&hand, &docker, &system, check).expect_err("after import");
            set_halt(None, None);
            let count = docker.execs.borrow().len();
            docker.workspace.borrow_mut().as_mut().unwrap().database = b"later\n".to_vec();
            if command == "update" {
                update(&plan, &docker, &system, check).expect("resume");
            } else {
                rollback(&hand, &docker, &system, check).expect("resume");
            }
            let calls = docker.execs.borrow();
            for word in ["delete", "import"] {
                assert!(position(&calls[count..], word).is_empty());
            }
            for word in ["export", "restore-check"] {
                assert_eq!(position(&calls[count..], word).len(), 1);
            }
            let workspace = docker.workspace.borrow();
            let live = workspace.as_ref().unwrap();
            assert_eq!(live.database, b"later\n");
            assert!(!live.maintenance());
        }
    }

    #[test]
    fn compose_rollback_keeps_an_uncertain_import_in_maintenance() {
        let (request, _key, _folder) = prepared("uncertain", false);
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let check = HealthCheck::at_once();
        update(&plan, &docker, &system, check).expect("update");
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .unwrap()
            .failing_imports = 1;
        let hand = RollbackRequest {
            install_dir: request.install_dir.clone(),
            backup_dir: request.backup_dir.clone(),
            id: None,
        };
        assert!(rollback(&hand, &docker, &system, check).is_err());
        assert!(update(&plan, &docker, &system, check).is_err());
        assert!(rollback(&hand, &docker, &system, check).is_err());
        assert_eq!(position(&docker.execs.borrow(), "import").len(), 1);
        assert!(docker.workspace.borrow().as_ref().unwrap().maintenance());
    }

    #[test]
    fn rollback_by_hand_restores_one_of_the_last_updates_and_refuses_an_older_one() {
        use std::cell::RefCell;
        use std::collections::BTreeMap;
        let (request, _key, folder) = prepared("hand", false);
        let system = FakeSystem::default();
        let docker = FakeDocker {
            workspace: RefCell::new(Some(crate::fake::WorkspaceBytes::new(
                b"rows-before\n".to_vec(),
                BTreeMap::from([("note.txt".into(), b"file-before\n".to_vec())]),
            ))),
            ..FakeDocker::default()
        };
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.healthy());
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .expect("workspace")
            .database = b"rows-after\n".to_vec();
        let rolled = rollback(
            &RollbackRequest {
                install_dir: request.install_dir.clone(),
                backup_dir: request.backup_dir.clone(),
                id: None,
            },
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("rollback");
        assert!(rolled.rolled_back);
        assert_eq!(rolled.backup, updated.backup);
        assert_eq!(
            docker
                .workspace
                .borrow()
                .as_ref()
                .expect("workspace")
                .database
                .as_slice(),
            b"rows-before\n"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0");

        let mut history = load_history(&request.install_dir).expect("history");
        let kept = history.entries[0].clone();
        history.entries = (0..ROLLBACK_KEEP)
            .map(|index| {
                let mut record = kept.clone();
                record.backup = format!("only-five-{index}");
                record
            })
            .collect();
        std::fs::write(
            folder.join("install").join("updates.json"),
            serde_json::to_string_pretty(&history).expect("json"),
        )
        .expect("history");
        let error =
            plan_rollback(&request.install_dir, Some(&updated.backup)).expect_err("too old");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        let plan = plan_rollback(&request.install_dir, None).expect("the newest of the five");
        assert_eq!(plan.backup, "only-five-0");
        std::fs::remove_dir_all(&folder).ok();
    }
}
