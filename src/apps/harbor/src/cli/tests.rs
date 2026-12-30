#![cfg(test)]

use super::*;
use clap::{CommandFactory, Parser};
use xlarge_harbor::actions::ACTIONS;
use xlarge_harbor::backup::Backup;
use xlarge_harbor::check::{Check, CheckReport, Level};
use xlarge_harbor::status::StatusReport;

#[test]
fn a_reading_can_be_asked_for_as_json() {
    let cli = Cli::try_parse_from(["xlarge", "check", "--json"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Check { json: true, .. })
    ));
    let cli = Cli::try_parse_from(["xlarge", "status"]).expect("parses");
    assert!(matches!(cli.command, Some(Command::Status { json: false })));
}

/// `xlharbor` is the previous name of this binary (ADR 0049). The same
/// arguments parse, and the alias prints the new name before it runs them.
#[test]
fn the_old_name_parses_the_same_command() {
    let now = Cli::try_parse_from(["xlarge", "status", "--json"]).expect("xlarge");
    let then = Cli::try_parse_from(["xlharbor", "status", "--json"]).expect("xlharbor");
    assert_eq!(now.install_dir, then.install_dir);
    assert!(matches!(now.command, Some(Command::Status { json: true })));
    assert!(matches!(then.command, Some(Command::Status { json: true })));
    assert_eq!(crate::RENAMED_NOTICE, "xlharbor is now xlarge");
}

#[test]
fn every_action_in_the_core_has_a_command() {
    for action in xlarge_harbor::actions::ACTIONS {
        let argv: Vec<&str> = match action.name {
            "check" => vec!["xlarge", "check"],
            "status" => vec!["xlarge", "status"],
            "install" => vec!["xlarge", "install", "--manifest", "release.json"],
            "logs" => vec!["xlarge", "logs", "server"],
            "backup" => vec!["xlarge", "backup"],
            "backup_list" => vec!["xlarge", "backup", "list"],
            "restore" => vec!["xlarge", "restore", "20260601T120000Z"],
            "update" => vec!["xlarge", "update", "--manifest", "release.json"],
            "rollback" => vec!["xlarge", "rollback"],
            other => panic!("the core has an action, {other}, with no test here"),
        };
        Cli::try_parse_from(&argv)
            .unwrap_or_else(|error| panic!("{} has no command: {error}", action.name));
    }
}

/// Spec 147: no action exists in only one face. The core's list is walked,
/// and both the command line and the MCP tools must be that list. Spec 172:
/// that same list runs on the local transport and as an SSH argument vector.
/// `xlarge mcp` and `xlarge fleet` are ways in, not actions. `backup schedule` is how the
/// backup action is installed for the night, not a second action.
/// `backup list` is the person's name for `backup_list`, so the walk records
/// that action once.
#[test]
fn no_action_exists_in_only_one_face() {
    use xlarge_harbor::Transport;

    let core: Vec<&str> = ACTIONS.iter().map(|action| action.name).collect();
    let tools = crate::mcp::tools();
    let tool_names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name"))
        .collect();
    assert_eq!(tool_names, core, "an MCP tool is missing or extra");

    let cli = Cli::command();
    let mut commands = Vec::new();
    for sub in cli.get_subcommands() {
        match sub.get_name() {
            "mcp" | "backup_list" | "fleet" | "trust" | "history" | "self-update" | "schedule"
            | "name" | "config" | "import" | "doctor" => {}
            "backup" => {
                commands.push("backup".to_string());
                for nested in sub.get_subcommands() {
                    match nested.get_name() {
                        "list" => commands.push("backup_list".to_string()),
                        "schedule" | "verify" => {}
                        other => commands.push(other.to_string()),
                    }
                }
            }
            other => commands.push(other.to_string()),
        }
    }
    let core_owned: Vec<String> = core.iter().map(|name| (*name).to_string()).collect();
    assert_eq!(commands, core_owned, "a command is missing or extra");

    let root = std::env::temp_dir().join(format!(
        "harbor-faces-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("install")).expect("install folder");
    let local = xlarge_harbor::Local {
        system: xlarge_harbor::fake::FakeSystem::default(),
        docker: xlarge_harbor::fake::FakeDocker::default(),
        firewall: xlarge_harbor::firewall::NoFirewall,
        install_dir: root.join("install"),
        backup_dir: root.join("backups"),
        release_keys: xlarge_harbor::signature::ReleaseKeys::default(),
    };

    for action in ACTIONS {
        assert!(
            tool_names.contains(&action.name),
            "{} has no MCP tool",
            action.name
        );
        assert!(
            commands.iter().any(|name| name == action.name),
            "{} has no command",
            action.name
        );

        let args: &[&str] = match action.name {
            "logs" => &["server"],
            "install" | "update" => &["--manifest", "release.json"],
            "restore" => &["20260601T120000Z"],
            _ => &[],
        };
        let argv = xlarge_harbor::ssh_argv("lab", action.name, args)
            .unwrap_or_else(|error| panic!("{} is not on ssh: {error}", action.name));
        assert_eq!(argv[0], "ssh", "{} is not started as ssh", action.name);
        assert!(argv.iter().any(|word| word == "BatchMode=yes"));
        assert!(argv.iter().any(|word| word == "StrictHostKeyChecking=yes"));
        assert!(argv.iter().any(|word| word == "ConnectTimeout=10"));
        assert!(
            argv.iter()
                .all(|word| !word.contains(' ') && !word.contains(';')),
            "{action:?} was joined into a shell string: {argv:?}"
        );
        let at = argv
            .iter()
            .position(|word| word == "xlarge")
            .expect("xlarge");
        let remote: Vec<&str> = argv[at..].iter().map(String::as_str).collect();
        Cli::try_parse_from(&remote)
            .unwrap_or_else(|error| panic!("{} over ssh is not a command: {error}", action.name));
        let ran = local.run(action.name, args);
        assert!(
            !matches!(ran, Err(xlarge_harbor::Error::UnknownAction(_))),
            "{} is not on the local transport: {ran:?}",
            action.name
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn backup_verify_parses() {
    let cli = Cli::try_parse_from(["xlarge", "backup", "verify", "20260601T120000Z", "--json"])
        .expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Backup {
            command: Some(BackupCommand::Verify { json: true, .. }),
            ..
        })
    ));
}

#[test]
fn update_check_parses_and_leaves_the_install_alone() {
    let cli = Cli::try_parse_from([
        "xlarge",
        "update",
        "--check",
        "--manifest",
        "release.json",
        "--json",
    ])
    .expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Update {
            check: true,
            json: true,
            ..
        })
    ));
}

#[test]
fn self_update_and_the_weekly_schedule_parse() {
    let cli =
        Cli::try_parse_from(["xlarge", "self-update", "xlarge-new", "--json"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::SelfUpdate { json: true, .. })
    ));
    let cli = Cli::try_parse_from([
        "xlarge",
        "schedule",
        "update",
        "weekly",
        "--window",
        "Sun 03:00",
        "--yes",
    ])
    .expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Schedule {
            command: UpdateScheduleCommand::Update { yes: true, .. }
        })
    ));
}

#[test]
fn doctor_fix_shows_each_plan_and_applies_only_on_yes() {
    let shown = Cli::try_parse_from(["xlarge", "doctor", "--fix"]).expect("parses");
    assert!(matches!(
        shown.command,
        Some(Command::Doctor {
            fix: true,
            yes: false,
            ..
        })
    ));
    let applying = Cli::try_parse_from(["xlarge", "doctor", "--fix", "--yes"]).expect("parses");
    assert!(matches!(
        applying.command,
        Some(Command::Doctor {
            fix: true,
            yes: true,
            ..
        })
    ));
    Cli::try_parse_from(["xlarge", "rollback"]).expect("rollback stays");

    let signals = xlarge_harbor::doctor::Signals {
        defender_scans_data: true,
        data_dir: r"C:\ProgramData\xlarge\data".into(),
        ..Default::default()
    };
    let report = xlarge_harbor::doctor::examine(Language::En, &signals, "08:41");
    let mut fixer = xlarge_harbor::doctor::MemoryFixer::default();
    let text = doctor_text(&report, true, false, &mut fixer);
    assert!(text.contains("Add-MpPreference"), "{text}");
    assert!(text.contains("Nothing was changed"), "{text}");
    assert!(fixer.calls.is_empty());
    let text = doctor_text(&report, true, true, &mut fixer);
    assert_eq!(fixer.calls, vec!["defender".to_string()]);
    assert!(text.contains("Applied: defender"), "{text}");
}

#[test]
fn history_parses() {
    let cli = Cli::try_parse_from(["xlarge", "history", "--json"]).expect("parses");
    assert!(matches!(cli.command, Some(Command::History { json: true })));
}

#[test]
fn trust_export_parses() {
    let cli = Cli::try_parse_from([
        "xlarge",
        "trust",
        "--export",
        "/tmp/trust",
        "--root",
        "/tmp/root.crt",
        "--json",
    ])
    .expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Trust { json: true, .. })
    ));
}

#[test]
fn name_config_and_import_parse() {
    let cli = Cli::try_parse_from([
        "xlarge",
        "name",
        "xl.example.com",
        "--dns",
        "--address",
        "10.0.0.5",
        "--yes",
        "--json",
    ])
    .expect("name parses");
    assert!(matches!(
        cli.command,
        Some(Command::Name {
            dns: true,
            yes: true,
            json: true,
            internet: false,
            ..
        })
    ));
    let cli = Cli::try_parse_from([
        "xlarge",
        "config",
        "smtp",
        "--host",
        "smtp.example.com",
        "--user",
        "xl",
        "--password-file",
        "/opt/yerly-xl/smtp.secret",
        "--json",
    ])
    .expect("smtp parses");
    assert!(matches!(
        cli.command,
        Some(Command::Config {
            command: ConfigCommand::Smtp {
                port: 587,
                json: true,
                ..
            }
        })
    ));
    let cli = Cli::try_parse_from(["xlarge", "config", "retention", "--days", "90"])
        .expect("retention parses");
    assert!(matches!(
        cli.command,
        Some(Command::Config {
            command: ConfigCommand::Retention { days: 90, .. }
        })
    ));
    let cli = Cli::try_parse_from(["xlarge", "import", "erp", "/tmp/erp"]).expect("import");
    assert!(matches!(
        cli.command,
        Some(Command::Import {
            command: ImportCommand::Erp { yes: false, .. }
        })
    ));
    let cli = Cli::command();
    let smtp = cli
        .find_subcommand("config")
        .expect("config")
        .find_subcommand("smtp")
        .expect("smtp");
    assert!(
        smtp.get_arguments()
            .all(|arg| arg.get_id() != "password" && arg.get_id() != "smtp_password"),
        "the password is a file path, not a flag"
    );
}

/// The MCP face is not in the core's action list: it is a way in, not a
/// thing to do. It is parsed here so `xlarge mcp` cannot drift away.
#[test]
fn the_mcp_face_is_a_command_and_writes_are_off_unless_asked() {
    let cli = Cli::try_parse_from(["xlarge", "mcp"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Mcp {
            allow_writes: false
        })
    ));
    let cli = Cli::try_parse_from(["xlarge", "mcp", "--allow-writes"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Mcp { allow_writes: true })
    ));
}

#[test]
fn fleet_add_status_and_check_parse_and_bare_fleet_is_the_screen() {
    let cli = Cli::try_parse_from(["xlarge", "fleet"]).expect("the screen");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet { command: None })
    ));
    let cli = Cli::try_parse_from(["xlarge", "fleet", "add", "lab", "user@lab"]).expect("add");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Add {
                ref name,
                ref host,
                yes: false,
            })
        }) if name == "lab" && host == "user@lab"
    ));
    let cli = Cli::try_parse_from(["xlarge", "fleet", "add", "lab", "host", "--yes"]).expect("yes");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Add { yes: true, .. })
        })
    ));
    let cli = Cli::try_parse_from(["xlarge", "fleet", "status", "--json"]).expect("status");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Status { json: true })
        })
    ));
    let cli = Cli::try_parse_from(["xlarge", "fleet", "check", "--json"]).expect("check");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Check { json: true })
        })
    ));
}

#[test]
fn fleet_writes_parse_as_a_plan_until_yes_and_restore_asks_twice() {
    let cli = Cli::try_parse_from(["xlarge", "fleet", "backup"]).expect("plan");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Backup {
                yes: false,
                json: false,
                group: None,
                ref servers,
            })
        }) if servers.is_empty()
    ));
    let cli = Cli::try_parse_from(["xlarge", "fleet", "backup", "lab", "--yes", "--json"])
        .expect("backup");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Backup {
                yes: true,
                json: true,
                ref servers,
                ..
            })
        }) if servers == &["lab".to_string()]
    ));
    let cli = Cli::try_parse_from([
        "xlarge",
        "fleet",
        "update",
        "--group",
        "test",
        "--pause",
        "5m",
        "--manifest",
        "release.json",
        "--yes",
    ])
    .expect("update");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Update {
                ref manifest,
                ref pause,
                ref group,
                yes: true,
                ..
            })
        }) if manifest == "release.json" && pause == "5m" && group.as_deref() == Some("test")
    ));
    let cli = Cli::try_parse_from(["xlarge", "fleet", "restore", "lab", "20260601T120000Z"])
        .expect("restore");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Restore {
                ref server,
                ref id,
                yes: false,
                confirm: false,
                ..
            })
        }) if server == "lab" && id == "20260601T120000Z"
    ));
    let cli = Cli::try_parse_from([
        "xlarge",
        "fleet",
        "restore",
        "lab",
        "20260601T120000Z",
        "--yes",
        "--confirm",
    ])
    .expect("confirm");
    assert!(matches!(
        cli.command,
        Some(Command::Fleet {
            command: Some(FleetCommand::Restore {
                yes: true,
                confirm: true,
                ..
            })
        })
    ));
    let cli = Cli::try_parse_from([
        "xlarge",
        "backup",
        "--json",
        "--operator",
        "alice",
        "--server",
        "lab",
    ])
    .expect("identity");
    assert_eq!(cli.operator.as_deref(), Some("alice"));
    assert_eq!(cli.server.as_deref(), Some("lab"));
    assert!(matches!(
        cli.command,
        Some(Command::Backup { json: true, .. })
    ));
}

#[test]
fn a_local_write_records_the_operator_the_fleet_sent() {
    let root = std::env::temp_dir().join(format!(
        "xlarge-audit-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch");
    let path = root.join("fleet.log");
    super::record_at(
        &path,
        &ActedAs {
            operator: Some("ada".to_string()),
            server: Some("lab".to_string()),
        },
        "backup",
        "ok",
    )
    .expect("line");
    super::record_at(
        &path,
        &ActedAs {
            operator: None,
            server: None,
        },
        "update",
        "rolled back",
    )
    .expect("local line");
    let text = std::fs::read_to_string(&path).expect("read");
    assert!(text.contains("\"operator\":\"ada\""), "{text}");
    assert!(text.contains("\"server\":\"lab\""), "{text}");
    assert!(text.contains("\"action\":\"backup\""), "{text}");
    assert!(text.contains("\"result\":\"ok\""), "{text}");
    assert!(text.contains("\"server\":\"local\""), "{text}");
    assert!(text.contains("\"action\":\"update\""), "{text}");
    assert!(text.contains("\"result\":\"rolled back\""), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_followed_log_parses_and_the_watcher_leaving_is_not_a_failure() {
    let cli =
        Cli::try_parse_from(["xlarge", "logs", "--json", "server", "--follow"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Logs {
            follow: true,
            json: true,
            lines: 200,
            ref service,
        }) if service == "server"
    ));
    assert_eq!(super::followed_log_exit(Ok(4)).expect("copied"), 0);
    let left = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "gone");
    assert_eq!(super::followed_log_exit(Err(left)).expect("left"), 0);
    let ended = std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "gone");
    assert_eq!(super::followed_log_exit(Err(ended)).expect("ended"), 0);
    let failed = std::io::Error::other("disk");
    assert!(super::followed_log_exit(Err(failed)).is_err());
}

#[test]
fn the_install_flags_become_the_answers() {
    let cli = Cli::try_parse_from([
        "xlarge",
        "--install-dir",
        "/srv/xl",
        "install",
        "--manifest",
        "release.json",
        "--domain",
        "lab.example.org",
        "--email",
        "it@example.org",
        "--language",
        "tr",
        "--yes",
    ])
    .expect("parses");
    assert_eq!(cli.install_dir, PathBuf::from("/srv/xl"));
    match cli.command {
        Some(Command::Install {
            domain,
            email,
            language,
            yes,
            ..
        }) => {
            assert_eq!(domain.as_deref(), Some("lab.example.org"));
            assert_eq!(email.as_deref(), Some("it@example.org"));
            assert_eq!(language.as_deref(), Some("tr"));
            assert!(yes);
        }
        other => panic!("not an install: {other:?}"),
    }
}

#[test]
fn the_backup_flags_become_the_request() {
    let cli = Cli::try_parse_from([
        "xlarge",
        "backup",
        "--backup-dir",
        "/srv/backups",
        "--keep",
        "7",
        "--json",
    ])
    .expect("parses");
    match cli.command {
        Some(Command::Backup {
            backup_dir,
            keep,
            tenant,
            json,
            command,
        }) => {
            assert_eq!(backup_dir, Some(PathBuf::from("/srv/backups")));
            assert_eq!(keep, 7);
            assert_eq!(tenant, "acme");
            assert!(json);
            assert!(command.is_none());
        }
        other => panic!("not a backup: {other:?}"),
    }
    let cli = Cli::try_parse_from(["xlarge", "backup", "list"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Backup {
            command: Some(BackupCommand::List { .. }),
            ..
        })
    ));
    let cli = Cli::try_parse_from(["xlarge", "backup", "schedule", "--yes"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Backup {
            command: Some(BackupCommand::Schedule { yes: true, .. }),
            ..
        })
    ));
}

#[test]
fn a_restore_without_the_word_changes_nothing() {
    let cli = Cli::try_parse_from(["xlarge", "restore", "20260601T120000Z"]).expect("parses");
    match cli.command {
        Some(Command::Restore { id, yes, .. }) => {
            assert_eq!(id, "20260601T120000Z");
            assert!(!yes);
        }
        other => panic!("not a restore: {other:?}"),
    }
}

#[test]
fn an_update_takes_a_file_or_an_address() {
    let cli =
        Cli::try_parse_from(["xlarge", "update", "--manifest", "release.json"]).expect("parses");
    match cli.command {
        Some(Command::Update { manifest, .. }) => {
            assert_eq!(manifest, "release.json");
        }
        other => panic!("not an update: {other:?}"),
    }
    let cli = Cli::try_parse_from([
        "xlarge",
        "update",
        "--manifest",
        "https://example.com/release.json",
        "--json",
    ])
    .expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Update { json: true, .. })
    ));
}

#[test]
fn the_human_check_names_the_levels() {
    let report = CheckReport {
        checks: vec![
            Check {
                id: "os".into(),
                level: Level::Pass,
                detail: "Debian GNU/Linux 13".into(),
            },
            Check {
                id: "docker".into(),
                level: Level::Fail,
                detail: "not found".into(),
            },
        ],
    };
    let text = render_check(&report);
    assert!(text.contains("ok    os"));
    assert!(text.contains("FAIL  docker"));
}

#[test]
fn an_empty_backup_folder_says_so() {
    let backups = xlarge_harbor::Backups {
        folder: PathBuf::from("/var/backups/yerly-xl"),
        ..Default::default()
    };
    let text = render_backup_list(&backups);
    assert!(text.contains("no backups"));
    assert!(!text.contains("left alone"), "{text}");
    let one = xlarge_harbor::Backups {
        folder: PathBuf::from("/var/backups/yerly-xl"),
        entries: vec![Backup {
            id: "20260601T120000Z".into(),
            time: "2026-06-01T12:00:00+00:00".into(),
            version: Some("0.1.0".into()),
            tenant: "acme".into(),
            bytes: 2048,
            files: 3,
        }],
        left_alone: vec!["holiday photos".into(), "red\u{1b}[31m".into()],
        unreadable: vec!["20260602T120000Z".into()],
    };
    let text = render_backup_list(&one);
    assert!(text.contains("20260601T120000Z"));
    assert!(text.contains("2.0 KiB"));
    assert!(
        text.contains("left alone, not a backup of this tool: holiday photos, red\\u{1b}[31m\n"),
        "{text}"
    );
    assert!(
        text.contains("not used, backup.json cannot be read: 20260602T120000Z\n"),
        "{text}"
    );
}

#[test]
fn a_restore_plan_names_its_steps_and_says_nothing_changed() {
    let request = BackupRequest::new(
        PathBuf::from("/opt/yerly-xl"),
        PathBuf::from("/var/backups/yerly-xl"),
    );
    let plan = RestorePlan {
        request,
        backup: Backup {
            id: "20260601T120000Z".into(),
            time: "2026-06-01T12:00:00+00:00".into(),
            version: Some("0.1.0".into()),
            tenant: "acme".into(),
            bytes: 10,
            files: 1,
        },
        safety: BackupPlan {
            request: BackupRequest::new(
                PathBuf::from("/opt/yerly-xl"),
                PathBuf::from("/var/backups/yerly-xl"),
            ),
            folder: PathBuf::from("/var/backups/yerly-xl/20260602T120000Z"),
            prune: Vec::new(),
            spare: None,
        },
    };
    let text = render_restore_plan(&plan);
    assert!(text.contains("20260601T120000Z"));
    assert!(text.contains("--yes"));
    assert_eq!(text.lines().count(), 7);
}

#[test]
fn a_rolled_back_update_says_what_came_back_and_what_is_left() {
    let updated = xlarge_harbor::Updated {
        from: "0.1.0".into(),
        to: "0.2.0".into(),
        backup: "20260601T120000Z".into(),
        rolled_back: true,
        detail: Some("not healthy: server".into()),
        health: StatusReport::default(),
    };
    let text = render_updated(&updated);
    assert!(text.contains("put back to 0.1.0"));
    assert!(text.contains("not healthy: server"));
    assert!(text.contains("20260601T120000Z"));
    assert!(!updated.healthy());
}

#[test]
fn install_skips_the_signature_check_only_when_asked_by_name() {
    let cli = Cli::try_parse_from([
        "xlarge",
        "install",
        "--manifest",
        "release.json",
        "--unsigned-manifest",
    ])
    .expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Install {
            unsigned_manifest: true,
            ..
        })
    ));
    let cli =
        Cli::try_parse_from(["xlarge", "install", "--manifest", "release.json"]).expect("parses");
    assert!(matches!(
        cli.command,
        Some(Command::Install {
            unsigned_manifest: false,
            ..
        })
    ));
}

/// `xlarge install` reads its manifest the way `xlarge update` does: a good
/// signature passes, a forged or missing one does not, and this build, which
/// carries no key yet, refuses every signed release until the person names
/// `--unsigned-manifest`, which says what it skipped.
#[test]
fn the_install_command_checks_the_manifest_signature_as_update_does() {
    use xlarge_harbor::fake::{FakeSystem, SIGNED_MANIFEST, release_keys, write_signed_manifest};
    use xlarge_harbor::signature::ReleaseKeys;
    let root = std::env::temp_dir().join(format!(
        "harbor-cli-install-signature-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("release.json");
    let signature = root.join("release.json.sig");
    let system = FakeSystem::default();
    let keys = release_keys();

    write_signed_manifest(&path).expect("signed");
    let (manifest, skipped) = super::install_manifest(&path, false, &keys, &system).expect("good");
    assert_eq!(manifest.version, "0.1.0");
    assert_eq!(skipped, None);

    std::fs::write(&path, SIGNED_MANIFEST.replace("0.1.0", "0.1.1")).expect("forged");
    let forged = super::install_manifest(&path, false, &keys, &system).expect_err("forged");
    assert!(
        matches!(forged, xlarge_harbor::Error::Signature(_)),
        "{forged}"
    );

    std::fs::write(&path, SIGNED_MANIFEST).expect("manifest");
    std::fs::remove_file(&signature).expect("no signature");
    let missing = super::install_manifest(&path, false, &keys, &system).expect_err("missing");
    assert!(
        matches!(missing, xlarge_harbor::Error::Signature(_)),
        "{missing}"
    );

    write_signed_manifest(&path).expect("signed");
    let built_in = super::install_manifest(&path, false, &ReleaseKeys::built_in(), &system);
    if ReleaseKeys::built_in().is_empty() {
        let refused = built_in.expect_err("a build with no key installs no release");
        assert!(
            refused.to_string().contains("--unsigned-manifest"),
            "{refused}"
        );
    }

    std::fs::remove_file(&signature).expect("no signature");
    let (manifest, skipped) =
        super::install_manifest(&path, true, &ReleaseKeys::built_in(), &system).expect("unsigned");
    assert_eq!(manifest.version, "0.1.0");
    let skipped = skipped.expect("the skip is printed");
    assert!(skipped.contains("--unsigned-manifest"), "{skipped}");
    assert!(skipped.contains("was not checked"), "{skipped}");
    let _ = std::fs::remove_dir_all(&root);
}
