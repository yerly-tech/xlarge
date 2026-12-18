//! The command line: every action the core has, and `--json` on the readings.

mod args;
mod fleet_commands;
mod outcome;
mod render;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use xlarge_harbor::backup::{self, BackupPlan, BackupRequest, RestorePlan, SchedulePlan};
use xlarge_harbor::check::{self, CheckRequest};
use xlarge_harbor::doctor;
use xlarge_harbor::firewall::SystemFirewall;
use xlarge_harbor::install;
use xlarge_harbor::manifest::ReleaseManifest;
use xlarge_harbor::signature::{ReleaseKeys, Side, Signatures};
use xlarge_harbor::status;
use xlarge_harbor::update::{ReleaseSource, RollbackRequest, UpdatePlan, UpdateRequest};
use xlarge_harbor::{
    Answers, DEFAULT_BACKUP_DIR, Docker, InstallPlan, Language, RealSystem, System, approval,
    https, human_bytes, office, release, store,
};

pub use args::{
    ActedAs, BackupCommand, Cli, Command, ConfigCommand, FleetCommand, ImportCommand,
    UpdateScheduleCommand,
};
pub use fleet_commands::{fleet_plan_json, fleet_status_json};
pub use render::{
    doctor_text, render_backup_list, render_check, render_install, render_restore_plan,
    render_restored, render_rollback, render_rollback_plan, render_schedule, render_status,
    render_updated, status_json,
};

use fleet_commands::{run_fleet, run_fleet_tui};
#[cfg(test)]
use outcome::record_at;
use outcome::{answered_rollback, answered_update, keep_error, note_outcome};

/// The release `xlarge install` writes, read as an update reads one, with the
/// key this binary carries. With `--unsigned-manifest` it is read unchecked,
/// and the line saying what was skipped comes back for standard error.
fn install_manifest(
    path: &Path,
    unsigned: bool,
    keys: &ReleaseKeys,
    system: &dyn System,
) -> Result<(ReleaseManifest, Option<String>), xlarge_harbor::Error> {
    let manifest = install::read_manifest(path, keys, unsigned, system)?;
    Ok((manifest, unsigned.then(|| install::unsigned_notice(path))))
}

/// Run one command against the real machine. The number is the exit code.
pub fn dispatch(
    command: Command,
    install_dir: PathBuf,
    acted: ActedAs,
) -> Result<u8, Box<dyn std::error::Error>> {
    let system = RealSystem;
    let docker = xlarge_harbor::docker::detect();
    // An update that was killed is finished or rolled back from its journal
    // before the command that was asked (ADR 0049). The files are not read
    // to guess which step that was.
    if let Some(updated) = xlarge_harbor::resume(
        &install_dir,
        &docker,
        &system,
        xlarge_harbor::HealthCheck::default(),
    )? {
        eprintln!(
            "an update was still open; {}",
            if updated.rolled_back {
                "it was rolled back"
            } else {
                "it was finished"
            }
        );
        match &command {
            Command::Update { json, .. } => {
                return answered_update(&acted, *json, updated);
            }
            Command::Rollback { json, .. } => {
                return answered_rollback(&acted, *json, updated);
            }
            _ => {}
        }
    }
    match command {
        Command::Check { json, domain } => {
            let mut request = CheckRequest::new(install_dir);
            if let Some(domain) = domain {
                request = request.with_domain(domain);
            }
            let report = check::run(&system, &docker, &request);
            if json {
                println!("{}", xlarge_harbor::action_json_pretty(&report)?);
            } else {
                print!("{}", render_check(&report));
            }
            Ok(u8::from(report.failed()))
        }
        Command::Status { json } => {
            let report = status::run(&docker, &system, &install_dir);
            if json {
                println!("{}", status_json(&report)?);
            } else {
                print!("{}", render_status(&report));
            }
            Ok(u8::from(!report.all_healthy()))
        }
        Command::Doctor { json, fix, yes } => {
            let report_status = status::run(&docker, &system, &install_dir);
            let signals = doctor::gather(&report_status, &doctor::Extras::default());
            let report = doctor::examine(
                Language::En,
                &signals,
                &doctor::scanned_label(system.clock()),
            );
            let mut fixer = doctor::SystemFixer {
                backup_dir: PathBuf::from(DEFAULT_BACKUP_DIR),
            };
            let text = doctor_text(&report, fix, yes, &mut fixer);
            if json && !fix {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{text}");
            }
            Ok(0)
        }
        Command::Install {
            manifest,
            unsigned_manifest,
            yes,
            domain,
            email,
            backup_dir,
            language,
            json,
        } => {
            let defaults = Answers::default();
            let answers = Answers {
                domain: domain.unwrap_or(defaults.domain),
                email: email.unwrap_or(defaults.email),
                install_dir,
                backup_dir: backup_dir.unwrap_or(defaults.backup_dir),
                language: match language {
                    Some(code) => Language::parse(&code)
                        .ok_or_else(|| format!("the language is `en` or `tr`, not `{code}`"))?,
                    None => defaults.language,
                },
            };
            let (manifest, skipped) = install_manifest(
                &manifest,
                unsigned_manifest,
                &ReleaseKeys::built_in(),
                &system,
            )?;
            if let Some(line) = skipped {
                eprintln!("{line}");
            }
            let plan = InstallPlan::new(answers, manifest)?;
            let installed = xlarge_harbor::install(&plan, &docker, &system, &SystemFirewall, yes)?;
            if json {
                println!("{}", xlarge_harbor::action_json_pretty(&installed)?);
            } else {
                print!("{}", render_install(&plan, &installed));
            }
            Ok(0)
        }
        Command::Logs {
            service,
            lines,
            json,
            follow,
        } => {
            if follow {
                // ssh always sends `--json` as well. A followed log is lines,
                // not one document: waiting to parse JSON would wait until
                // the person leaves. The stream stays open on purpose; it
                // ends when they do (design rule 8). `json` is therefore
                // ignored on this path.
                let _ = json;
                stream_logs(&docker, &install_dir, &service, lines)
            } else {
                let logs = docker
                    .logs(&install_dir, &service, lines)
                    .map_err(xlarge_harbor::Error::Docker)?;
                if json {
                    println!(
                        "{}",
                        xlarge_harbor::action_json_pretty(&serde_json::json!({
                            "service": service,
                            "logs": logs,
                        }))?
                    );
                } else {
                    print!("{logs}");
                }
                Ok(0)
            }
        }
        Command::Backup {
            backup_dir,
            keep,
            tenant,
            json,
            command,
        } => {
            let mut request = BackupRequest::new(
                install_dir,
                backup_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_BACKUP_DIR)),
            );
            request.keep = keep;
            request.tenant = tenant;
            match command {
                Some(BackupCommand::List { json }) => {
                    let backups = backup::list(&request.backup_dir)?;
                    if json {
                        println!("{}", xlarge_harbor::action_json_pretty(&backups)?);
                    } else {
                        print!("{}", render_backup_list(&backups));
                    }
                    Ok(0)
                }
                Some(BackupCommand::Verify { id, json }) => {
                    let workspace = request.backup_dir.join(format!(".verify-{id}"));
                    let drill = match store::verify_into(&request.backup_dir, &id, &workspace) {
                        Ok(drill) => drill,
                        Err(error) => {
                            let _ = std::fs::remove_dir_all(&workspace);
                            return Err(error.into());
                        }
                    };
                    let _ = std::fs::remove_dir_all(&workspace);
                    if json {
                        println!("{}", xlarge_harbor::action_json_pretty(&drill)?);
                    } else {
                        println!(
                            "backup {id} verifies ({} files, {})",
                            drill.files,
                            human_bytes(drill.bytes)
                        );
                    }
                    Ok(0)
                }
                Some(BackupCommand::Schedule { yes, json }) => {
                    let plan = SchedulePlan::new(&request, &system);
                    let scheduled = backup::schedule(&plan, &system, yes)?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&scheduled)?);
                    } else {
                        print!("{}", render_schedule(&scheduled));
                    }
                    Ok(0)
                }
                None => {
                    let plan = BackupPlan::new(&request, &system)?;
                    let taken = match backup::backup(&plan, &docker) {
                        Ok(taken) => taken,
                        Err(error) => return Err(keep_error(&acted, "backup", error).into()),
                    };
                    note_outcome(&acted, "backup", "ok")?;
                    if json {
                        println!("{}", xlarge_harbor::action_json_pretty(&taken)?);
                    } else {
                        println!(
                            "backup {} in {} ({} files, {})",
                            taken.id,
                            request.backup_dir.display(),
                            taken.files,
                            human_bytes(taken.bytes)
                        );
                        if !plan.prune.is_empty() {
                            println!("removed {} older backup(s)", plan.prune.len());
                        }
                    }
                    Ok(0)
                }
            }
        }
        Command::BackupList { json } => {
            let backups = backup::list(&PathBuf::from(DEFAULT_BACKUP_DIR))?;
            if json {
                println!("{}", xlarge_harbor::action_json_pretty(&backups)?);
            } else {
                print!("{}", render_backup_list(&backups));
            }
            Ok(0)
        }
        Command::Restore {
            id,
            backup_dir,
            yes,
            json,
        } => {
            let request = BackupRequest::new(
                install_dir,
                backup_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_BACKUP_DIR)),
            );
            let plan = RestorePlan::new(&request, &id, &system)?;
            if !yes {
                if json {
                    println!("{}", xlarge_harbor::action_json_pretty(&plan)?);
                } else {
                    print!("{}", render_restore_plan(&plan));
                }
                return Ok(0);
            }
            let restored = match backup::restore(&plan, &docker, &system) {
                Ok(restored) => restored,
                Err(error) => return Err(keep_error(&acted, "restore", error).into()),
            };
            let result = if restored.healthy() {
                "ok"
            } else {
                "not healthy"
            };
            note_outcome(&acted, "restore", result)?;
            if json {
                println!("{}", xlarge_harbor::action_json_pretty(&restored)?);
            } else {
                print!("{}", render_restored(&restored));
            }
            Ok(u8::from(!restored.healthy()))
        }
        Command::Mcp { allow_writes } => {
            crate::mcp::serve(
                Box::new(system),
                Box::new(docker),
                install_dir,
                allow_writes,
            )?;
            Ok(0)
        }
        Command::Update {
            manifest,
            backup_dir,
            check,
            json,
        } => {
            let request = UpdateRequest::new(
                install_dir,
                backup_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_BACKUP_DIR)),
                ReleaseSource::parse(&manifest),
            );
            if check {
                let note = xlarge_harbor::update::check_only(&request, &system)?;
                if json {
                    println!("{}", xlarge_harbor::action_json_pretty(&note)?);
                } else {
                    println!(
                        "{}",
                        xlarge_harbor::strings::say(
                            Language::En,
                            "harbor.update.ready",
                            &[("to", &note.to), ("from", &note.from)],
                        )
                    );
                }
                return Ok(0);
            }
            let plan = UpdatePlan::new(&request, &system)?;
            let updated = match xlarge_harbor::update(
                &plan,
                &docker,
                &system,
                xlarge_harbor::HealthCheck::default(),
            ) {
                Ok(updated) => updated,
                Err(error) => return Err(keep_error(&acted, "update", error).into()),
            };
            answered_update(&acted, json, updated)
        }
        Command::Rollback {
            id,
            backup_dir,
            yes,
            json,
        } => {
            let backup_dir = backup_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_BACKUP_DIR));
            if !yes {
                let plan = xlarge_harbor::plan_rollback(&install_dir, id.as_deref())?;
                if json {
                    println!("{}", xlarge_harbor::action_json_pretty(&plan)?);
                } else {
                    print!("{}", render_rollback_plan(&plan));
                }
                return Ok(0);
            }
            let request = RollbackRequest {
                install_dir,
                backup_dir,
                id,
            };
            let updated = match xlarge_harbor::rollback(
                &request,
                &docker,
                &system,
                xlarge_harbor::HealthCheck::default(),
            ) {
                Ok(updated) => updated,
                Err(error) => return Err(keep_error(&acted, "rollback", error).into()),
            };
            answered_rollback(&acted, json, updated)
        }
        Command::SelfUpdate {
            binary,
            signature,
            mldsa,
            json,
        } => {
            let destination = std::env::current_exe()?;
            // A file that is not there is named by the check, side by side.
            let read = |given: Option<PathBuf>, side: Side| {
                std::fs::read_to_string(given.unwrap_or_else(|| side.path_beside(&binary))).ok()
            };
            let signatures = Signatures {
                ed25519: read(signature, Side::Ed25519),
                mldsa: read(mldsa, Side::MlDsa87),
            };
            let replaced = release::self_update(&release::SelfUpdate {
                destination,
                candidate: binary,
                signatures,
                keys: ReleaseKeys::built_in(),
            })?;
            if json {
                println!("{}", xlarge_harbor::action_json_pretty(&replaced)?);
            } else {
                println!(
                    "{}",
                    xlarge_harbor::strings::say(
                        Language::En,
                        "harbor.self_update.replaced",
                        &[
                            ("path", &replaced.path.display().to_string()),
                            ("bytes", &replaced.bytes.to_string()),
                        ],
                    )
                );
            }
            Ok(0)
        }
        Command::Schedule { command } => match command {
            UpdateScheduleCommand::Update {
                cadence,
                window,
                manifest,
                yes,
                json,
            } => {
                let program = std::env::current_exe()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|_| "xlarge".to_string());
                let unit_dir = match release::host_of(&system) {
                    release::ScheduleHost::Launchd => PathBuf::from("/Library/LaunchDaemons"),
                    release::ScheduleHost::Windows => install_dir.clone(),
                    _ => PathBuf::from(xlarge_harbor::backup::UNIT_DIR),
                };
                let plan = release::plan_update_schedule(
                    &program, &manifest, &cadence, &window, &unit_dir, &system,
                )?;
                let written = release::write_update_schedule(&plan, &system, yes)?;
                if json {
                    println!("{}", xlarge_harbor::action_json_pretty(&written)?);
                } else {
                    let code = if written.enabled {
                        "harbor.update.schedule_on"
                    } else {
                        "harbor.update.schedule_off"
                    };
                    println!("{}", xlarge_harbor::strings::say(Language::En, code, &[]));
                    println!("{}", written.text);
                }
                Ok(0)
            }
        },
        Command::History { json } => {
            let lines = approval::read_history(&approval::history_path(&install_dir))?;
            if json {
                println!("{}", xlarge_harbor::action_json_pretty(&lines)?);
            } else if lines.is_empty() {
                println!(
                    "{}",
                    xlarge_harbor::strings::say(Language::En, "harbor.history.empty", &[])
                );
            } else {
                for line in lines {
                    println!(
                        "{} {} {} {}",
                        line.when, line.who, line.plan_id, line.result
                    );
                }
            }
            Ok(0)
        }
        Command::Trust { export, root, json } => {
            let bytes = std::fs::read(&root)?;
            let exported = https::export_trust(&bytes, &export)?;
            if json {
                println!("{}", xlarge_harbor::action_json_pretty(&exported)?);
            } else {
                println!("root: {}", exported.root.display());
                println!("guide: {}", exported.guide_en.display());
                println!("guide: {}", exported.guide_tr.display());
            }
            Ok(0)
        }
        Command::Name {
            domain,
            internet,
            dns,
            address,
            yes,
            json,
        } => {
            if internet && dns {
                return Err(xlarge_harbor::Error::Usage(
                    "a name is either on the internet or an office name".into(),
                )
                .into());
            }
            if yes && address.is_none() {
                return Err(xlarge_harbor::Error::Usage(
                    "an address is needed before the record is accepted".into(),
                )
                .into());
            }
            let reach = if internet {
                office::Reach::Internet
            } else {
                office::Reach::Office { controls_dns: dns }
            };
            let certificate = office::certificate_for(reach);
            let sentence = office::certificate_sentence(certificate, Language::En);
            // MemoryDns records the yes in this process. It does not start
            // PowerShell and it does not contact a DNS server.
            let record = match address {
                Some(address) => {
                    let mut writer = office::MemoryDns::default();
                    Some(office::active_directory(
                        &office::AddressRecord {
                            name: domain,
                            address,
                        },
                        yes,
                        &mut writer,
                    )?)
                }
                None => None,
            };
            if json {
                println!(
                    "{}",
                    xlarge_harbor::action_json_pretty(&NameReport {
                        certificate: certificate.code(),
                        sentence,
                        record,
                    })?
                );
            } else {
                println!("{sentence}");
                if let Some(plan) = &record {
                    println!("{}", plan.command);
                    let code = if plan.applied {
                        "harbor.name.record_written"
                    } else {
                        "harbor.name.record_waiting"
                    };
                    println!("{}", xlarge_harbor::strings::say(Language::En, code, &[]));
                }
            }
            Ok(0)
        }
        Command::Config { command } => {
            let path = install_dir.join("config.toml");
            match command {
                ConfigCommand::Show { json } => {
                    let settings = office::load_settings(&path)?;
                    print_office_settings(json, &settings)?;
                    Ok(0)
                }
                ConfigCommand::Smtp {
                    host,
                    port,
                    user,
                    password_file,
                    json,
                } => {
                    let mut settings = office::load_settings(&path)?;
                    settings.smtp_host = host;
                    settings.smtp_port = port;
                    settings.smtp_user = user;
                    settings.smtp_password_file = password_file.display().to_string();
                    office::save_settings(&path, &settings)?;
                    print_office_saved(json, &settings)
                }
                ConfigCommand::Alarms {
                    email,
                    webhook,
                    json,
                } => {
                    let mut settings = office::load_settings(&path)?;
                    if let Some(email) = email {
                        settings.alarm_email = email;
                    }
                    if let Some(webhook) = webhook {
                        settings.alarm_webhook = webhook;
                    }
                    office::save_settings(&path, &settings)?;
                    print_office_saved(json, &settings)
                }
                ConfigCommand::Proxy { http, json } => {
                    let mut settings = office::load_settings(&path)?;
                    settings.proxy = http;
                    office::save_settings(&path, &settings)?;
                    print_office_saved(json, &settings)
                }
                ConfigCommand::Retention { days, json } => {
                    let mut settings = office::load_settings(&path)?;
                    settings.log_days = days;
                    office::save_settings(&path, &settings)?;
                    print_office_saved(json, &settings)
                }
            }
        }
        Command::Import { command } => match command {
            ImportCommand::Erp { folder, yes, json } => {
                let mut door = office::FolderDoor::default();
                let outcome = office::import_erp(&folder, yes, &mut door)?;
                if json {
                    println!("{}", xlarge_harbor::action_json_pretty(&outcome)?);
                } else {
                    let code = if outcome.committed {
                        "harbor.import.committed"
                    } else {
                        "harbor.import.dry_run"
                    };
                    let partners = outcome.counts.partners.to_string();
                    let products = outcome.counts.products.to_string();
                    let invoices = outcome.counts.invoices.to_string();
                    println!(
                        "{}",
                        xlarge_harbor::strings::say(
                            Language::En,
                            code,
                            &[
                                ("partners", &partners),
                                ("products", &products),
                                ("invoices", &invoices),
                            ],
                        )
                    );
                }
                Ok(0)
            }
        },
        Command::Fleet { command } => match command {
            Some(command) => run_fleet(command),
            None => run_fleet_tui(),
        },
    }
}

/// What `xlarge name` prints.
#[derive(serde::Serialize)]
struct NameReport {
    /// `harbor.name.public`, `harbor.name.dns01`, or `harbor.name.internal`.
    certificate: &'static str,
    /// That sentence, in English.
    sentence: String,
    /// The Active Directory command, when an address was given.
    record: Option<office::AdPlan>,
}

/// Print the settings. The password file is not opened.
fn print_office_settings(
    json: bool,
    settings: &office::Settings,
) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        println!("{}", xlarge_harbor::action_json_pretty(settings)?);
    } else {
        println!("smtp_host: {}", settings.smtp_host);
        println!("smtp_port: {}", settings.smtp_port);
        println!("smtp_user: {}", settings.smtp_user);
        println!("smtp_password_file: {}", settings.smtp_password_file);
        println!("alarm_email: {}", settings.alarm_email);
        println!("alarm_webhook: {}", settings.alarm_webhook);
        println!("proxy: {}", settings.proxy);
        println!("log_days: {}", settings.log_days);
    }
    Ok(())
}

/// Print the saved settings, or the sentence that the password stayed in its file.
fn print_office_saved(
    json: bool,
    settings: &office::Settings,
) -> Result<u8, Box<dyn std::error::Error>> {
    if json {
        println!("{}", xlarge_harbor::action_json_pretty(settings)?);
    } else {
        println!(
            "{}",
            xlarge_harbor::strings::say(Language::En, "harbor.config.saved", &[])
        );
    }
    Ok(0)
}

/// Copy a followed log to standard output. The watcher leaving (a closed
/// pipe, or the stream ending) is a normal stop, not a failure.
fn followed_log_exit(copied: std::io::Result<u64>) -> Result<u8, std::io::Error> {
    match copied {
        Ok(_) => Ok(0),
        Err(error)
            if error.kind() == std::io::ErrorKind::BrokenPipe
                || error.kind() == std::io::ErrorKind::UnexpectedEof =>
        {
            Ok(0)
        }
        Err(error) => Err(error),
    }
}

/// Follow one service until the stream ends or the watcher leaves, then reap
/// the docker process.
fn stream_logs(
    docker: &xlarge_harbor::docker::ComposeEngine,
    install_dir: &std::path::Path,
    service: &str,
    lines: usize,
) -> Result<u8, Box<dyn std::error::Error>> {
    let mut child = docker
        .follow_logs(install_dir, service, lines)
        .map_err(xlarge_harbor::Error::Docker)?;
    let Some(mut stdout) = child.stdout.take() else {
        drop(child.kill());
        drop(child.wait());
        return Err(xlarge_harbor::Error::Docker("the log stream did not open".into()).into());
    };
    let copied = std::io::copy(&mut stdout, &mut std::io::stdout());
    drop(stdout);
    drop(child.kill());
    drop(child.wait());
    Ok(followed_log_exit(copied)?)
}
