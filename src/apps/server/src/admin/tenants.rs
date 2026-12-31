use super::backups::check_name;
use super::users::{print_code, text_of};
use super::*;

/// A tenant's whole life, as commands. Administration is a command line before
/// it is a screen (ADR 0006): a customer that can only be created by clicking
/// is a customer that cannot be created by a script, and the previous system
/// made every one of them by hand against the database.
#[derive(Subcommand)]
pub(crate) enum TenantCommand {
    /// Register a tenant, give it a database, apply the modules it is given.
    /// Safe to run twice.
    Create {
        #[arg(long)]
        tenant: String,
        /// What to call it in the interface. Defaults to the key.
        #[arg(long)]
        name: Option<String>,
        /// The first person who may administer it. A sign-in code is printed
        /// unless a password file is given; no password is ever set by default.
        #[arg(long)]
        owner: Option<String>,
        /// Set the owner's password from this file instead of printing a code.
        /// The password never appears in the command's arguments.
        #[arg(long, requires = "owner")]
        owner_password_file: Option<PathBuf>,
        /// IANA name, such as Europe/Istanbul
        #[arg(long)]
        timezone: Option<String>,
        /// Three letters, such as TRY
        #[arg(long)]
        base_currency: Option<String>,
        /// The country package this workspace loads. Only `tr` is a package
        /// this build stores. Left out, the country stays empty and the old
        /// seeds still run.
        #[arg(long)]
        country: Option<String>,
        /// Where it starts its life
        #[arg(long, value_parser = parse_state)]
        state: Option<State>,
        /// What kind of business it is, given that kind's modules and what
        /// they depend on, and the laboratory its starting rows: `laboratory`,
        /// `manufacturing`, `retail`, `cafe`, `restaurant`, `grocery`,
        /// `pharmacy`, `hairdresser`, `wholesale`, `services`,
        /// `field_service`, `workshop`, `construction`, `consulting`,
        /// `software` or `general` (spec 081). Without one, every community
        /// module but the laboratory's.
        #[arg(long)]
        vertical: Option<String>,
        /// A sandbox: how long it lives, such as `24h` or `7d`. A server that
        /// serves many workspaces removes it when the time is up (ADR 0026).
        #[arg(long, value_parser = parse_lifetime)]
        expires_in: Option<chrono::Duration>,
    },
    /// List every tenant with its state
    List,
    /// Move a tenant to another state. The database refuses a move the
    /// lifecycle does not allow.
    State {
        #[arg(long)]
        tenant: String,
        #[arg(long = "to", value_parser = parse_state)]
        to: State,
    },
    /// Write a tenant out whole, as text that `import` can replay
    Export {
        #[arg(long)]
        tenant: String,
        /// Where to write it. Left out, it goes to standard output.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Replay an export into a new tenant
    Import {
        /// The key of the new tenant. It must not exist yet.
        #[arg(long)]
        tenant: String,
        /// Override the workspace name saved in the takeout.
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        file: PathBuf,
        /// Put a deleted tenant back under its own key: what a restore does
        /// after it deleted the tenant. One that is not deleted is refused.
        #[arg(long)]
        over_deleted: bool,
    },
    /// Sign everybody out of a tenant
    EndSessions {
        #[arg(long)]
        tenant: String,
    },
    /// Seal a tenant's signing keys again under a new server key. Run it before
    /// the server starts with the new one; what is signed does not change. The
    /// tenant is brought up to this build first, and may be suspended.
    ResealSigningKeys {
        #[arg(long)]
        tenant: String,
        /// The file of the key they are sealed with now
        #[arg(long)]
        from: PathBuf,
        /// The file of the key to seal them with
        #[arg(long)]
        to: PathBuf,
    },
    /// Remove a tenant's database. Its data does not come back.
    Delete {
        #[arg(long)]
        tenant: String,
        /// Required. Deleting takes the data and leaves only the name.
        #[arg(long)]
        yes: bool,
    },
    /// Prove a tenant's newest nightly takeout comes back: restore it into a
    /// throwaway tenant, read its people, its files and its audit chain, and
    /// remove it again whatever the reading found. One command, so a server
    /// can run it as a named operation (`restore-check`).
    RestoreCheck {
        /// Whose takeouts. Left out, the newest night's, one workspace a day
        /// in turn: on the hosted service none of them is the one to check.
        #[arg(long)]
        tenant: Option<String>,
        /// The folder the nightly takeouts are written to
        #[arg(long, env = "XLARGE_BACKUPS", default_value = "/backups")]
        dir: PathBuf,
        /// One takeout, by its own path, whatever it is called
        #[arg(long, conflicts_with = "tenant")]
        file: Option<PathBuf>,
    },
}

/// A lifetime as a person writes one: a number and `h` or `d`.
pub(crate) fn parse_lifetime(raw: &str) -> std::result::Result<chrono::Duration, String> {
    let raw = raw.trim();
    // At the last character, not the last byte: `24µ` has a letter two bytes
    // long at the end, and splitting inside it panics.
    let at = raw.char_indices().last().map_or(0, |(at, _)| at);
    let (number, unit) = raw.split_at(at);
    let n: i64 = number
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("`{raw}` is not a lifetime: write 24h or 7d"))?;
    match unit {
        "h" => Ok(chrono::Duration::hours(n)),
        "d" => Ok(chrono::Duration::days(n)),
        _ => Err(format!("`{raw}` is not a lifetime: write 24h or 7d")),
    }
}

pub(crate) fn parse_state(raw: &str) -> std::result::Result<State, String> {
    State::from_str(raw).map_err(|_| {
        let names: Vec<&str> = State::ALL.iter().map(|state| state.as_str()).collect();
        format!("expected one of: {}", names.join(", "))
    })
}

pub(crate) async fn tenant_command(db: &Db, store: &Store, command: TenantCommand) -> Result<()> {
    // Every verb reads or writes the registry, and a database that has never
    // been used has no registry yet. Bringing it up to date here means no
    // command has to be run before another one works.
    tenant::migrate(db).await?;
    match command {
        TenantCommand::Create {
            tenant,
            name,
            owner,
            owner_password_file,
            timezone,
            base_currency,
            state,
            vertical,
            country,
            expires_in,
        } => {
            // The demo's sandboxes and the hosted service's own addresses are
            // nobody's workspace (ADR 0026).
            tenant::refuse_reserved(&tenant)?;
            let owner_password = owner_password_file
                .as_ref()
                .map(|path| {
                    std::fs::read_to_string(path).map_err(|err| {
                        tracing::error!(error = %err, path = %path.display(), "cannot read the owner password");
                        AppError::internal("tenant.owner_password_not_read")
                            .with("path", path.display())
                    })
                })
                .transpose()?
                .map(|password| password.trim_end_matches(['\r', '\n']).to_string());
            let (record, applied) = provision_as(
                db,
                NewTenant {
                    name: name.unwrap_or_else(|| tenant.clone()),
                    key: tenant,
                    timezone,
                    base_currency,
                    state,
                },
                vertical.as_deref(),
                country.as_deref(),
            )
            .await?;
            println!(
                "tenant {} is {}, {applied} module schema(s) applied",
                record.key, record.state
            );
            if let Some(lifetime) = expires_in {
                let last = db.clock().now() + lifetime;
                tenant::expire_at(db, &record.key, last).await?;
                println!("it is removed after {}", last.format("%Y-%m-%d %H:%M UTC"));
            }
            let handle = db.tenant(&record.id()?).await?;
            note_in_the_chain(
                &handle,
                &record.key,
                "tenant.create",
                serde_json::json!({ "name": record.name, "state": record.state }),
            )
            .await?;
            if let Some(email) = owner {
                let (ctx, registry) = as_the_machine(db, store, &record.key).await?;
                let user = registry
                    .call(
                        &ctx,
                        "identity.invite",
                        serde_json::json!({ "email": email, "name": email, "role": Role::Owner.as_str() }),
                    )
                    .await?;
                let id = text_of(&user, "id");
                let email = text_of(&user, "email");
                println!("owner {email} invited");
                if let Some(password) = owner_password {
                    if identity::has_password(ctx.handle(), &id).await? {
                        println!("owner {email} keeps the password they already had");
                    } else {
                        registry
                            .call(
                                &ctx,
                                "identity.set_password",
                                serde_json::json!({ "email": email, "password": password }),
                            )
                            .await?;
                        println!("owner {email} has the password from the file");
                    }
                } else {
                    print_code(ctx.handle(), &record.key, &email).await?;
                }
            }
            Ok(())
        }
        TenantCommand::List => {
            for record in tenant::list(db).await? {
                println!(
                    "{:<20} {:<10} {:<18} {:<4} {}",
                    record.key, record.state, record.timezone, record.base_currency, record.name
                );
            }
            Ok(())
        }
        TenantCommand::State { tenant, to } => {
            // Nothing is said to a workspace that is gone. Opening one would
            // make its database again — a `DEFINE USER` on a database that is
            // not there creates it — and the command would then fail on a
            // chain that does not exist, having left a workspace behind.
            if tenant::get(db, &tenant).await?.state()? == State::Deleted {
                return Err(AppError::new("tenant.deleted").on_field("tenant"));
            }
            let record = tenant::set_state(db, &tenant, to).await?;
            // Written straight to the workspace's chain rather than through its
            // door, because the door is exactly what a suspension closes.
            let handle = db.tenant(&record.id()?).await?;
            note_in_the_chain(
                &handle,
                &record.key,
                "tenant.set_state",
                serde_json::json!({ "to": record.state }),
            )
            .await?;
            println!("tenant {} is {}", record.key, record.state);
            Ok(())
        }
        TenantCommand::Export { tenant, out } => {
            // Written as it is read, one file at a time, and the rows as the
            // database sends them (spec 012): the nightly takeout runs in
            // 512 MiB (2026-10-27; it was 256, and that day a takeout was
            // killed at 251 MB), and a workspace's files may come to more
            // than that.
            match out {
                Some(path) => {
                    let not_written = |err: std::io::Error| {
                        tracing::error!(error = %err, path = %path.display(), "cannot write the export");
                        AppError::internal("tenant.export_not_written").with("path", path.display())
                    };
                    // Under another name until it is whole, so a takeout that
                    // stopped half way is never where a whole one is looked for.
                    let mut partial = path.clone().into_os_string();
                    partial.push(".part");
                    let partial = PathBuf::from(partial);
                    let written = async {
                        let file =
                            xlarge_platform::takeout::new_file(&partial).map_err(not_written)?;
                        let mut writer = std::io::BufWriter::new(file);
                        let files = tenant::export_to(db, store, &tenant, &mut writer).await?;
                        writer
                            .into_inner()
                            .map_err(|err| not_written(err.into_error()))?
                            .sync_all()
                            .map_err(not_written)?;
                        std::fs::rename(&partial, &path).map_err(not_written)?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                                .map_err(not_written)?;
                        }
                        Result::Ok(files)
                    };
                    let files = match written.await {
                        Ok(files) => files,
                        Err(err) => {
                            let _ = std::fs::remove_file(&partial);
                            return Err(err);
                        }
                    };
                    println!("{} written to {} ({files} files)", tenant, path.display());
                }
                None => {
                    let mut writer = std::io::BufWriter::new(std::io::stdout().lock());
                    tenant::export_to(db, store, &tenant, &mut writer).await?;
                }
            }
            Ok(())
        }
        TenantCommand::Import {
            tenant,
            name,
            file,
            over_deleted,
        } => {
            // Opened, not read whole: the file is read once to check every
            // line and once to write, one file at a time (spec 012).
            std::fs::metadata(&file).map_err(|err| {
                tracing::error!(error = %err, path = %file.display(), "cannot read the export");
                AppError::new("tenant.export_not_read").with("path", file.display())
            })?;
            let open = || std::fs::File::open(&file).map(std::io::BufReader::new);
            let file_name = file.display().to_string();
            let to = Landing {
                key: &tenant,
                name: name.as_deref().unwrap_or_default(),
                over_deleted,
            };
            let (record, report) = restore_onto(db, store, to, open, &file_name).await?;
            // How many files came back with it, so a restore rehearsal reads
            // its files as well as its rows (spec 021).
            let files = store
                .keys(&xlarge_platform::files::prefix_of(&record.id()?))
                .await?
                .len();
            println!(
                "tenant {} restored from {} ({files} files)",
                record.key,
                file.display()
            );
            for module in report.required {
                eprintln!("Module {module:?} was switched on because another module needs it.");
            }
            let manifests = modules::manifests()?;
            for module in report.not_granted {
                if report.expired.contains(&module) {
                    eprintln!("The grant for module {module:?} has expired.");
                } else if let Some(dependency) = report.blocked_by.get(&module) {
                    eprintln!(
                        "This server could not grant module {module:?} because it needs {dependency:?}."
                    );
                } else if manifests.iter().any(|m| {
                    m.key == module && m.edition == xlarge_platform::manifest::Edition::Enterprise
                }) {
                    eprintln!(
                        "{module} is an enterprise module and is not granted again by itself: \
                         xlarge-server admin entitlement grant --tenant {} --module {module}",
                        record.key
                    );
                } else if manifests.iter().any(|m| m.key == module) {
                    eprintln!(
                        "{module} was not granted because it is outside this server's free list"
                    );
                } else {
                    eprintln!("This build does not carry module {module:?}.");
                }
            }
            Ok(())
        }
        TenantCommand::EndSessions { tenant } => {
            // Opening a deleted one would make its database again.
            let record = tenant::get(db, &tenant).await?;
            if record.state()? == State::Deleted {
                return Err(AppError::new("tenant.deleted").on_field("tenant"));
            }
            let handle = db.tenant(&record.id()?).await?;
            identity::end_every_session(&handle).await?;
            note_in_the_chain(
                &handle,
                &record.key,
                "tenant.end_sessions",
                serde_json::json!({}),
            )
            .await?;
            println!("everybody is signed out of {}", record.key);
            Ok(())
        }
        TenantCommand::ResealSigningKeys { tenant, from, to } => {
            use xlarge_platform::second_step::Key;
            let (from, to) = (Key::from_file(&from)?, Key::from_file(&to)?);
            // Not the door a request goes through: a workspace that is kept
            // and not served has keys too, and one left out could not sign
            // when it is opened again. It stays closed. Opening a deleted one
            // would make its database again.
            let record = tenant::get(db, &tenant).await?;
            if record.state()? == State::Deleted {
                return Err(AppError::new("tenant.deleted").on_field("tenant"));
            }
            // As a start does: right after an upgrade this is the first
            // command, and the schema before refuses a new seal.
            let server = db.tenant_as_server(&record.id()?).await?;
            bring_up_to_date(&server).await?;
            let handle = db.tenant(&record.id()?).await?;
            let (on, _) = modules::modules_on(&handle).await?;
            if !on.contains("esign") {
                return Err(AppError::not_found("esign.no_key"));
            }
            let sealed = xlarge_module_esign::signing::seal_again(&handle, &from, &to).await?;
            // Written when all of it was done before, too: a run that stopped
            // before this line left no entry.
            note_in_the_chain(
                &handle,
                &record.key,
                "esign.seal_again",
                serde_json::json!({
                    "keys": sealed.under_new, "moved": sealed.moved, "left": sealed.left,
                    "from": from.id(), "to": to.id(),
                }),
            )
            .await?;
            let (keys, key) = (sealed.under_new, &record.key);
            if sealed.moved == 0 {
                println!(
                    "{keys} signing keys of {key} were already sealed with the new server key"
                );
            } else {
                println!(
                    "{keys} signing keys of {key} are sealed with the new server key, {} of them now",
                    sealed.moved
                );
            }
            if sealed.left > 0 {
                eprintln!(
                    "{} earlier signing keys of {key} open with neither server key and stay as they \
                     are. They sign nothing; what they signed is still checked.",
                    sealed.left
                );
            }
            Ok(())
        }
        TenantCommand::Delete { tenant, yes } => {
            // Nothing here is recoverable, so the confirmation is a flag rather
            // than a prompt: a script has to say it too.
            if !yes {
                return Err(AppError::new("tenant.delete_needs_confirmation")
                    .with("tenant", &tenant)
                    .with("flag", "--yes"));
            }
            let record = tenant::delete(db, store, &tenant).await?;
            println!("tenant {} deleted, its database is gone", record.key);
            Ok(())
        }
        TenantCommand::RestoreCheck { tenant, dir, file } => {
            let file = match (file, tenant) {
                (Some(file), _) => file,
                (None, Some(tenant)) => newest_takeout(&dir, &tenant)?,
                (None, None) => a_newest_takeout(&dir, chrono::Utc::now().date_naive())?,
            };
            check_restore(db, store, &file, &check_name(chrono::Utc::now())).await
        }
    }
}

/// A handle on a tenant that is registered and open. These commands go through
/// the same door a request does, so an operator cannot work on a tenant the
/// product would refuse to serve.
///
/// Reading the chain is the exception and has its own way in (`audit_command`):
/// checking what was done is a different question from serving a request, and a
/// workspace kept for archiving would otherwise never be checkable again.
pub(crate) async fn tenant_handle(db: &Db, tenant: &str) -> Result<xlarge_platform::db::Handle> {
    tenant::migrate(db).await?;
    xlarge_platform::context::door(db, tenant).await
}
