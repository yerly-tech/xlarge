//! Every `xlarge-server admin` command (spec 087): workspaces made, listed, exported, imported and deleted; people; schemas; the chain; entitlements; the demo; and what they share: provisioning, restoring, the machine's note in a workspace's chain.

use super::*;

/// The product's words as gettext (spec 195). Export writes one PO file per
/// module per language. Import puts a PO file back into that language and
/// refuses a key the product does not have.
#[derive(Subcommand)]
pub(crate) enum WordsCommand {
    /// Write `{module}.{language}.po` for tr, en and de
    Export {
        /// The tree whose `i18n` folders are read
        #[arg(long)]
        root: std::path::PathBuf,
        /// Where the PO files are written
        #[arg(long)]
        out: std::path::PathBuf,
    },
    /// Put one PO file back into one language
    Import {
        /// The tree whose `i18n` folders are written
        #[arg(long)]
        root: std::path::PathBuf,
        #[arg(long)]
        language: String,
        #[arg(long)]
        file: std::path::PathBuf,
    },
}

pub(crate) fn words_command(command: WordsCommand) -> Result<()> {
    match command {
        WordsCommand::Export { root, out } => {
            let count = xlarge_platform::po::export_tree(&root, &out)?;
            println!("{count} files");
            Ok(())
        }
        WordsCommand::Import {
            root,
            language,
            file,
        } => {
            let count = xlarge_platform::po::import_tree(&root, &language, &file)?;
            println!("{count} words");
            Ok(())
        }
    }
}

/// The addresses demo visitors gave: counted, and removed when their owner
/// asks. Never listed: an operator answers a request about one address, and
/// does not browse them.
#[derive(Subcommand)]
pub(crate) enum DemoCommand {
    /// How many addresses are kept, and how many asked for news
    Leads,
    /// Remove every address kept for this e-mail, as its owner asked
    Forget {
        #[arg(long)]
        email: String,
    },
}

/// Scheduled work, for an operator who wants to see or push it.
#[derive(Subcommand)]
pub(crate) enum JobsCommand {
    /// Every job, with its schedule and how it went
    List {
        #[arg(long)]
        tenant: String,
    },
    /// Ask for a job to run at the next pass
    Run {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        key: String,
    },
}

/// Which modules a tenant may use. No row means denied, so this is the only
/// place a module becomes available to anybody.
#[derive(Subcommand)]
pub(crate) enum EntitlementCommand {
    /// Everything granted to a tenant, live or not
    List {
        #[arg(long)]
        tenant: String,
    },
    /// Let a tenant use a module
    Grant {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        module: String,
        /// Why, for whoever reads this in a year
        #[arg(long)]
        note: Option<String>,
    },
    /// Stop a tenant using a module. The row stays, switched off.
    Revoke {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        module: String,
    },
}

/// Who may come in, and as what. Every verb here works on one tenant, because
/// people live inside a tenant and nowhere else.
#[derive(Subcommand)]
pub(crate) enum UserCommand {
    /// Invite someone. Prints a sign-in code; there is no default password.
    Invite {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_parser = parse_role, default_value = "staff")]
        role: Role,
    },
    /// Everyone in a tenant, with their role
    List {
        #[arg(long)]
        tenant: String,
    },
    /// Change what someone may do. Ends every session they hold.
    Role {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
        #[arg(long = "to", value_parser = parse_role)]
        to: Role,
    },
    /// Set a password. Ends every session they hold.
    Password {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
        /// Left out, it is read from standard input, which keeps it out of the
        /// shell history.
        #[arg(long)]
        password: Option<String>,
    },
    /// Print a fresh sign-in code for someone who cannot get in
    Code {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
    },
    /// End every session one person holds
    Revoke {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
    },
    /// Issue a session for an agent acting for this person. Shown once.
    AgentToken {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
    },
    /// Take a person's authenticator app away, on the owner's word, and end
    /// their sessions; their next sign-in sets one up (spec 031). The only way
    /// a lost phone is fixed: no code or link by e-mail resets it.
    ResetSecondStep {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
    },
}

pub(crate) fn parse_role(raw: &str) -> std::result::Result<Role, String> {
    Role::from_str(raw).map_err(|_| {
        let names: Vec<&str> = Role::ALL.iter().map(|role| role.as_str()).collect();
        format!("expected one of: {}", names.join(", "))
    })
}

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

#[cfg(test)]
mod lifetimes {
    #[test]
    fn a_lifetime_is_hours_or_days_and_nothing_else() {
        assert_eq!(
            super::parse_lifetime("24h"),
            Ok(chrono::Duration::hours(24))
        );
        assert_eq!(super::parse_lifetime(" 7d "), Ok(chrono::Duration::days(7)));
        for wrong in ["", "h", "0h", "-3d", "24", "24m", "24µ", "µ"] {
            assert!(super::parse_lifetime(wrong).is_err(), "{wrong}");
        }
    }
}

pub(crate) fn parse_state(raw: &str) -> std::result::Result<State, String> {
    State::from_str(raw).map_err(|_| {
        let names: Vec<&str> = State::ALL.iter().map(|state| state.as_str()).collect();
        format!("expected one of: {}", names.join(", "))
    })
}

#[derive(Subcommand)]
pub(crate) enum SchemaAction {
    Apply {
        /// One workspace. Leave it out and pass --all for every one of them.
        #[arg(long, conflicts_with = "all", required_unless_present = "all")]
        tenant: Option<String>,
        /// Every workspace this server knows, in one pass: what a release
        /// does. It stops at the first one that refuses, and says which.
        #[arg(long)]
        all: bool,
    },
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
                        let mut options = std::fs::OpenOptions::new();
                        options.create(true).truncate(true).write(true);
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::OpenOptionsExt;
                            options.mode(0o600);
                        }
                        let file = options.open(&partial).map_err(not_written)?;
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
            let label = match name {
                Some(name) => name,
                // Put back under its own key, it keeps its own name.
                None if over_deleted => tenant::get(db, &tenant)
                    .await
                    .map_or_else(|_| tenant.clone(), |was| was.name),
                None => tenant.clone(),
            };
            let file_name = file.display().to_string();
            let to = Landing {
                key: &tenant,
                name: &label,
                over_deleted,
            };
            let (record, to_grant) = restore_onto(db, store, to, open, &file_name).await?;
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
            let manifests = modules::manifests()?;
            for module in to_grant {
                let Some(manifest) = manifests.iter().find(|m| m.key == module) else {
                    eprintln!("{module:?} was not granted because this build does not carry it");
                    continue;
                };
                if manifest.edition == xlarge_platform::manifest::Edition::Community {
                    eprintln!(
                        "{module} was not granted because it is outside this server's free list"
                    );
                    continue;
                }
                eprintln!(
                    "{module} is an enterprise module and is not granted again by itself: \
                     xlarge-server admin entitlement grant --tenant {} --module {module}",
                    record.key
                );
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

/// A throwaway workspace name: the second the check ran and a random tail,
/// so two checks in one second never stand on one another.
fn check_name(at: chrono::DateTime<chrono::Utc>) -> String {
    let random: String = xlarge_platform::ids::new_id()
        .to_ascii_lowercase()
        .chars()
        .rev()
        .take(8)
        .collect();
    format!("check_{}_{random}", at.format("%Y%m%d%H%M%S"))
}

/// Restore a takeout under `check` and read it back, removing `check` only
/// when this call made it. An import refused with `tenant.exists` names a
/// workspace somebody else already holds: deleting it would take their data.
pub(crate) async fn check_restore(
    db: &Db,
    store: &Store,
    file: &std::path::Path,
    check: &str,
) -> Result<()> {
    let open = || std::fs::File::open(file).map(std::io::BufReader::new);
    let file_name = file.display().to_string();
    let read = async {
        let to = Landing {
            key: check,
            name: check,
            over_deleted: false,
        };
        let (record, _) = restore_onto(db, store, to, open, &file_name).await?;
        let handle = db.tenant(&record.id()?).await?;
        // Every file the takeout carried is read back through the same
        // guard a reader goes through: a changed file fails the check
        // and is named, even when its row still says it is whole.
        let mut files = 0usize;
        for row in xlarge_platform::files::list(&handle).await? {
            xlarge_platform::files::read(&handle, store, &row.id)
                .await
                .map_err(|err| err.with("file", &row.name))?;
            files += 1;
        }
        let people = identity::list_users(&handle).await?.len();
        let chain = audit_line(&handle).await?;
        Result::Ok((people, files, chain))
    }
    .await;
    // Removed whatever the reading found, a restore that stopped half way
    // included: a check never leaves a workspace it made behind. One the
    // import refused as already there is somebody else and stays.
    let made = !matches!(&read, Err(error) if error.code == "tenant.exists");
    let removed = if made {
        tenant::delete(db, store, check).await.map(|_| ())
    } else {
        Ok(())
    };
    let (people, files, chain) = read?;
    removed?;
    println!(
        "{} restored as {check}: {people} people, {files} files, {chain}; {check} removed",
        file.display()
    );
    Ok(())
}

#[cfg(test)]
mod checks {
    use super::*;
    use xlarge_platform::db::Handle;

    async fn empty_chain() -> Result<Handle> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&handle).await?;
        Ok(handle)
    }

    async fn append(handle: &Handle) -> Result<audit::Entry> {
        note_in_the_chain_by_the_machine(handle, "acme", "test.write", serde_json::json!({}))
            .await?;
        Ok(audit::head(handle).await?.expect("just appended"))
    }

    #[tokio::test]
    async fn audit_line_names_the_newest_entry() -> Result<()> {
        let handle = empty_chain().await?;
        append(&handle).await?;
        let last = append(&handle).await?;
        assert_eq!(
            audit_line(&handle).await?,
            format!(
                "the chain is whole: 2 entries, head #{} {}",
                last.seq, last.hash
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn audit_line_rejects_a_head_that_moved_after_verification() -> Result<()> {
        let handle = empty_chain().await?;
        let first = append(&handle).await?;
        let second = append(&handle).await?;
        for (entries, head) in [(0, Some(first)), (1, Some(second)), (1, None)] {
            let error = audit_head(entries, head).expect_err("the two reads disagree");
            assert_eq!(error.code, "db.conflict");
        }
        Ok(())
    }

    #[tokio::test]
    async fn audit_line_changes_when_the_end_is_cut_off() -> Result<()> {
        let handle = empty_chain().await?;
        let first = append(&handle).await?;
        let last = append(&handle).await?;
        let before = audit_line(&handle).await?;
        handle
            .conn()
            .query(
                "REMOVE EVENT audit_is_append_only ON TABLE audit; DELETE audit WHERE seq = $seq",
            )
            .bind(("seq", last.seq))
            .await?
            .check()?;
        let after = audit_line(&handle).await?;
        assert!(before.ends_with(&format!("head #{} {}", last.seq, last.hash)));
        assert!(after.ends_with(&format!("head #{} {}", first.seq, first.hash)));

        // The saved head can be replaced even when the chain grows past it.
        let lookup = "SELECT VALUE hash FROM audit WHERE seq = 2;";
        let missing: Vec<String> = handle.conn().query(lookup).await?.take(0)?;
        assert!(missing.is_empty());
        note_in_the_chain_by_the_machine(
            &handle,
            "acme",
            "test.replacement",
            serde_json::json!({}),
        )
        .await?;
        let newest = append(&handle).await?;
        assert_eq!(newest.seq, 3);
        assert!(audit_line(&handle).await?.ends_with(&newest.hash));
        let hashes: Vec<String> = handle.conn().query(lookup).await?.take(0)?;
        assert_eq!(hashes.len(), 1);
        assert_ne!(hashes[0], last.hash);
        Ok(())
    }

    #[tokio::test]
    async fn audit_line_for_an_empty_chain() -> Result<()> {
        let handle = empty_chain().await?;
        assert_eq!(
            audit_line(&handle).await?,
            "the chain is whole: 0 entries, no head"
        );
        Ok(())
    }

    #[test]
    fn a_check_name_has_the_second_and_a_random_tail() {
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-04T10:11:12Z")
            .expect("a moment")
            .with_timezone(&chrono::Utc);
        let first = check_name(at);
        let second = check_name(at);
        assert!(first.starts_with("check_20261204101112_"), "{first}");
        assert_ne!(first, second);
        assert!(first.len() <= 40, "{first}");
        assert!(xlarge_platform::db::TenantId::parse(first).is_ok());
    }
}

/// The nightly takeouts in a folder, named as `deploy/server/backup.sh` names
/// them (`<key>-<YYYY-MM-DD>.xlarge`): whose each is, its day, and where. A
/// key may hold a dash; the day is the name's last ten letters.
pub(crate) fn takeouts(dir: &std::path::Path) -> Result<Vec<(String, chrono::NaiveDate, PathBuf)>> {
    let unread = |err: std::io::Error| {
        tracing::error!(error = %err, path = %dir.display(), "cannot read the takeouts' folder");
        AppError::new("tenant.takeouts_not_read").with("path", dir.display())
    };
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(unread)? {
        let entry = entry.map_err(unread)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".xlarge") else {
            continue;
        };
        // A key of one letter or more, a dash, and a day.
        let Some(at) = stem
            .len()
            .checked_sub(11)
            .filter(|at| *at > 0 && stem.is_char_boundary(*at))
        else {
            continue;
        };
        let (key, day) = stem.split_at(at);
        let Some(day) = day
            .strip_prefix('-')
            .and_then(|day| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        else {
            continue;
        };
        found.push((key.to_string(), day, entry.path()));
    }
    Ok(found)
}

/// A tenant's newest nightly takeout in a folder; the takeouts of another key
/// that begins with this one are never taken for it.
pub(crate) fn newest_takeout(dir: &std::path::Path, tenant: &str) -> Result<PathBuf> {
    takeouts(dir)?
        .into_iter()
        .filter(|(key, _, _)| key == tenant)
        .max_by_key(|(_, day, _)| *day)
        .map(|(_, _, path)| path)
        .ok_or_else(|| AppError::new("tenant.no_takeout").with("tenant", tenant))
}

/// One of the newest night's takeouts, whoever's, for a check that names no
/// workspace (the hosted service, spec 084): a different one each day, in the
/// order of their keys, so every workspace's comes round.
pub(crate) fn a_newest_takeout(dir: &std::path::Path, today: chrono::NaiveDate) -> Result<PathBuf> {
    use chrono::Datelike as _;
    let found = takeouts(dir)?;
    let Some(night) = found.iter().map(|(_, day, _)| *day).max() else {
        return Err(AppError::new("tenant.no_takeouts").with("path", dir.display()));
    };
    let mut newest: Vec<_> = found
        .into_iter()
        .filter(|(_, day, _)| *day == night)
        .collect();
    newest.sort_by(|a, b| a.0.cmp(&b.0));
    let count = i32::try_from(newest.len()).unwrap_or(i32::MAX);
    let turn = usize::try_from(today.num_days_from_ce().rem_euclid(count)).unwrap_or(0);
    Ok(newest.swap_remove(turn).2)
}

/// Bring one workspace's database up to what this build expects: the
/// platform's own tables first, then each module this workspace has been
/// given (spec 154; the door's, since spec 080, with this build's modules).
pub(crate) async fn bring_up_to_date(handle: &xlarge_platform::db::Handle) -> Result<usize> {
    xlarge_door::restore::bring_up_to_date(&modules::XlargeProduct, handle).await
}

/// Remove what the workspace carries and this build does not define (the
/// door's, with this build's modules).
#[cfg(test)]
pub(crate) async fn remove_what_this_build_does_not_define(
    handle: &xlarge_platform::db::Handle,
    moment: xlarge_door::restore::Moment,
) -> Result<usize> {
    xlarge_door::restore::remove_what_this_build_does_not_define(
        &modules::XlargeProduct,
        handle,
        moment,
    )
    .await
}

/// The events, functions and parameters this build defines in a workspace.
#[cfg(test)]
pub(crate) fn defined_by_this_build() -> std::collections::BTreeSet<(&'static str, String)> {
    xlarge_door::restore::defined_by_this_build(&modules::XlargeProduct)
}

/// A module is granted only once everything it depends on is.
///
/// `depends_on` is derived from what a module actually reaches (contract rule
/// 10), so a module granted without its dependencies is a module whose screens
/// open onto another module's action that refuses them: stock's issue screen
/// picks from `products.list`, and a workspace without products would draw an
/// empty picker and call it the data.
pub(crate) async fn dependencies_are_granted(db: &Db, tenant: &str, module: &str) -> Result<()> {
    let Some(manifest) = modules::manifests()?.into_iter().find(|m| m.key == module) else {
        return Ok(());
    };
    let live = entitlement::live(db, tenant).await?;
    for needed in &manifest.depends_on {
        if !live.contains(needed) {
            return Err(AppError::new("entitlement.needs_dependency")
                .with("module", module)
                .with("needs", needed));
        }
    }
    Ok(())
}

/// A module is revoked only while nothing granted depends on it — the other
/// half of the rule above, or revoking products would leave stock granted and
/// broken.
pub(crate) async fn nothing_granted_needs(db: &Db, tenant: &str, module: &str) -> Result<()> {
    let live = entitlement::live(db, tenant).await?;
    for manifest in modules::manifests()? {
        if live.contains(&manifest.key) && manifest.depends_on.iter().any(|d| d == module) {
            return Err(AppError::new("entitlement.needed_by")
                .with("module", module)
                .with("by", manifest.key));
        }
    }
    Ok(())
}

/// Register a tenant, give it a database and bring the modules it is given
/// up to date (spec 154). This is the one path a tenant comes into existence
/// by, and it is safe to run twice: the previous system had no such path at
/// all.
///
/// A workspace of no particular kind: what the tests that are not about a
/// laboratory start from. The commands always say which kind, if any.
#[cfg(test)]
pub(crate) async fn provision(db: &Db, input: NewTenant) -> Result<(Tenant, usize)> {
    provision_as(db, input, None, None).await
}

/// `provision`, for a kind of business (spec 004, spec 081): the kind's
/// modules and what they depend on are given, and what it starts with is
/// sown — only the laboratory sows anything.
pub(crate) async fn provision_as(
    db: &Db,
    input: NewTenant,
    vertical: Option<&str>,
    country: Option<&str>,
) -> Result<(Tenant, usize)> {
    provision_with_plan(db, input, vertical, country, xlarge_platform::plan::on()).await
}

pub(crate) async fn provision_with_plan(
    db: &Db,
    input: NewTenant,
    vertical: Option<&str>,
    country: Option<&str>,
    plans: bool,
) -> Result<(Tenant, usize)> {
    if let Some(key) = vertical
        && !workspace::kinds()?.iter().any(|known| known.key == key)
    {
        return Err(crate::kinds::no_such(key));
    }
    // Refused before the workspace exists. `tr` is the only package.
    let package = accepted_package(country)?;
    // The currency a workspace keeps its books in is one ISO 4217 has, checked
    // against the list this build's `currency` module carries (spec 013). The
    // platform checks three letters and nothing more, on purpose: the list is
    // a module's to keep current.
    if let Some(code) = input.base_currency.as_deref()
        && xlarge_module_currency::iso::find(code).is_none()
    {
        return Err(AppError::new("currency.unknown")
            .with("currency", code)
            .on_field("base_currency"));
    }
    let record = tenant::create(db, input).await?;
    // The server's own hand: defining what a module's schema defines —
    // a sequence, among other things — is not a workspace user's to do.
    let handle = db.tenant_as_server(&record.id()?).await?;
    // The platform's own tables come first: a tenant with modules and no way
    // to sign in is a tenant nobody can use.
    let applied = bring_up_to_date(&handle).await?;
    // Chosen before the grants, so the package loads and the old seeds do
    // not assume Turkiye on their own (spec 186).
    let record = choose_before_the_grants(db, &handle, &record.key, package.as_deref()).await?;

    // Plans (spec 145): a new workspace is the free plan and the core, and
    // its kind is remembered without the modules the kind would have added.
    // A server with no plan grants the community modules, as before.
    if plans {
        workspace::begin_on_free(db, &handle, &record.key, vertical).await?;
    } else {
        grant_community(db, &handle, &record.key, vertical).await?;
    }
    Ok((record, applied))
}

/// A sign-up on a server with plans (spec 145): the tenant starts in `trial`,
/// and the apps the visitor chose are what the trial turns on first. The
/// kind is remembered. An operator's `tenant create` does not come here.
pub async fn provision_trial(
    db: &Db,
    mut input: NewTenant,
    vertical: Option<&str>,
    country: Option<&str>,
    apps: &[String],
    language: &str,
) -> Result<(Tenant, usize)> {
    if let Some(key) = vertical
        && !workspace::kinds()?.iter().any(|known| known.key == key)
    {
        return Err(crate::kinds::no_such(key));
    }
    let package = accepted_package(country)?;
    if let Some(code) = input.base_currency.as_deref()
        && xlarge_module_currency::iso::find(code).is_none()
    {
        return Err(AppError::new("currency.unknown")
            .with("currency", code)
            .on_field("base_currency"));
    }
    input.state = Some(State::Trial);
    let record = tenant::create(db, input).await?;
    let handle = db.tenant_as_server(&record.id()?).await?;
    let applied = bring_up_to_date(&handle).await?;
    let record = choose_before_the_grants(db, &handle, &record.key, package.as_deref()).await?;
    workspace::begin_on_trial(db, &handle, &record.key, vertical, apps, language).await?;
    Ok((record, applied))
}

/// `tr` after trimming, or nothing when the opener left the country out.
/// Anything else is `country.unknown` and no workspace is made.
fn accepted_package(country: Option<&str>) -> Result<Option<String>> {
    country.map(xlarge_platform::country::accept).transpose()
}

/// Write the package on the workspace and on the registry, before the
/// module seeds run. An empty choice leaves both as they are. A registry
/// write that still refuses removes a choice this call has just written.
async fn choose_before_the_grants(
    db: &Db,
    handle: &xlarge_platform::db::Handle,
    key: &str,
    package: Option<&str>,
) -> Result<Tenant> {
    let Some(package) = package else {
        return tenant::get(db, key).await;
    };
    xlarge_platform::country::commit_choice(db, handle, key, package).await?;
    tenant::get(db, key).await
}

/// Load the country package when this grant is one of the three the
/// package fills, and a country is already chosen. The package skips a
/// module whose schema is absent, and a second load adds nothing.
///
/// The call lives here so `modules.rs` still names each module once.
pub(crate) async fn load_country_package_after_grant(
    handle: &xlarge_platform::db::Handle,
    key: &str,
) -> Result<()> {
    if !matches!(key, "accounting" | "tax" | "invoice") {
        return Ok(());
    }
    if xlarge_platform::country::chosen(handle).await?.is_none() {
        return Ok(());
    }
    xlarge_module_country::seed(handle).await?;
    Ok(())
}

/// Mark an existing workspace as Turkiye and, when that mark writes the
/// choice, load the package in the same pass. The mark stays in the
/// platform. It still does not rename a book (spec 186).
pub(crate) async fn mark_existing_and_load(
    db: &Db,
    handle: &xlarge_platform::db::Handle,
    key: &str,
) -> Result<bool> {
    let marked = xlarge_platform::country::mark_existing(db, handle, key).await?;
    if marked {
        xlarge_module_country::seed(handle).await?;
    }
    Ok(marked)
}

/// Grant what a workspace's kind wants, or every community module but the
/// verticals' own where it is no kind, and name the enterprise modules that were
/// not granted (`workspace::grant_kinds`, spec 081).
///
/// Community means the code is here and it is yours. An enterprise module is
/// granted one at a time, by somebody who decided to.
///
/// **The handle is passed in rather than opened here**, because provisioning is
/// not a request. This used to call `tenant_handle`, which goes through
/// `context::door` and refuses any state that is not trial or active — so
/// `tenant create --state prospect` applied all nine schemas and then died with
/// `tenant.not_served`: no entitlement row, no `tenant.create` entry in the
/// chain, no owner invited, and nothing that would ever run this again. The
/// operator followed the refusal's own advice, set the state to active, invited
/// an owner, and every module screen answered `entitlement.not_enabled`.
pub(crate) async fn grant_community(
    db: &Db,
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    vertical: Option<&str>,
) -> Result<Vec<String>> {
    workspace::grant_kinds(db, handle, tenant, vertical).await
}

/// Put a workspace back from its takeout, ready to use: the door's restore
/// (spec 080) grants the kind's modules and community modules switched on
/// before the move. It returns the names that need the operator's attention.
pub(crate) async fn restore_onto<R, F>(
    db: &Db,
    store: &Store,
    to: Landing<'_>,
    open: F,
    from: &str,
) -> Result<(Tenant, Vec<String>)>
where
    R: std::io::BufRead,
    F: Fn() -> std::io::Result<R>,
{
    let restored =
        xlarge_door::restore::restore_onto(&modules::XlargeProduct, db, store, to, open, from)
            .await?;
    // What the takeout uses stays on: the restore granted it, and a plan
    // row keeps a later boot from turning any of it off (spec 145).
    if xlarge_platform::plan::on() {
        xlarge_platform::plan::grandfather_if_unset(db, to.key).await?;
    }
    Ok(restored)
}

/// `restore_onto` a new key, from a takeout held as text.
#[cfg(test)]
pub(crate) async fn restore(
    db: &Db,
    store: &Store,
    key: &str,
    name: &str,
    dump: &str,
    from: &str,
) -> Result<(Tenant, Vec<String>)> {
    let open = || Ok(std::io::Cursor::new(dump.as_bytes()));
    let to = Landing {
        key,
        name,
        over_deleted: false,
    };
    restore_onto(db, store, to, open, from).await
}

/// A workspace, as the operator at the server's own command line, and the
/// registry to act through. A command that changes people goes through the
/// same check and leaves the same entry as a button does, and the entry says
/// the operator did it. Before, the command line wrote straight to the tables,
/// and somebody with a shell could make themselves an owner while the chain
/// said nothing had happened.
pub(crate) async fn as_the_machine(
    db: &Db,
    store: &Store,
    tenant: &str,
) -> Result<(Ctx, xlarge_platform::registry::Registry)> {
    tenant::migrate(db).await?;
    let ctx = Ctx::operator(db, store, tenant).await?;
    Ok((ctx, modules::registry()?))
}

/// Something the command line did that is not an action, written to the chain
/// anyway: handing out a way in, and a workspace's own lifecycle. The entry
/// names the operator, who typed the command.
pub(crate) async fn note_in_the_chain(
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
) -> Result<()> {
    note_in_the_chain_as(
        &identity::Principal::operator(),
        handle,
        tenant,
        action,
        input,
    )
    .await
}

/// The machine's own work that is not an action, written to the chain anyway:
/// the workspace a sign-up just made.
pub(crate) async fn note_in_the_chain_by_the_machine(
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
) -> Result<()> {
    note_in_the_chain_as(
        &identity::Principal::system(),
        handle,
        tenant,
        action,
        input,
    )
    .await
}

async fn note_in_the_chain_as(
    principal: &identity::Principal,
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
) -> Result<()> {
    audit::write(
        handle,
        audit::Record {
            // Not about one record of a module's (spec 008).
            subject: None,
            tenant,
            action,
            principal,
            input: Some(input),
            before: None,
            after: None,
        },
    )
    .await
    .map(|_| ())
}

/// A text field of an action's answer.
pub(crate) fn text_of(value: &serde_json::Value, field: &str) -> String {
    value[field].as_str().unwrap_or_default().to_string()
}

/// The user commands. Each one opens the tenant it was given and nothing else,
/// and each one that changes somebody goes through the registry.
pub(crate) async fn user_command(db: &Db, store: &Store, command: UserCommand) -> Result<()> {
    match command {
        UserCommand::Invite {
            tenant,
            email,
            name,
            role,
        } => {
            let (ctx, registry) = as_the_machine(db, store, &tenant).await?;
            let user = registry
                .call(
                    &ctx,
                    "identity.invite",
                    serde_json::json!({
                        "name": name.unwrap_or_else(|| email.clone()),
                        "email": email,
                        "role": role.as_str(),
                    }),
                )
                .await?;
            let email = text_of(&user, "email");
            println!("{email} invited as {}", text_of(&user, "role"));
            print_code(ctx.handle(), &tenant, &email).await
        }
        UserCommand::List { tenant } => {
            let handle = tenant_handle(db, &tenant).await?;
            for user in identity::list_users(&handle).await? {
                println!(
                    "{:<32} {:<12} {:<10} {}",
                    user.email, user.role, user.state, user.name
                );
            }
            Ok(())
        }
        UserCommand::Role { tenant, email, to } => {
            let (ctx, registry) = as_the_machine(db, store, &tenant).await?;
            let user = registry
                .call(
                    &ctx,
                    "identity.set_role",
                    serde_json::json!({ "email": email, "role": to.as_str() }),
                )
                .await?;
            println!(
                "{} is now {}; their sessions have ended",
                text_of(&user, "email"),
                text_of(&user, "role")
            );
            Ok(())
        }
        UserCommand::Password {
            tenant,
            email,
            password,
        } => {
            let (ctx, registry) = as_the_machine(db, store, &tenant).await?;
            let password = match password {
                Some(password) => password,
                None => read_line()?,
            };
            // The same rule as anywhere else, and the password itself never
            // reaches the chain: the registry takes it out before writing.
            let user = registry
                .call(
                    &ctx,
                    "identity.set_password",
                    serde_json::json!({ "email": email, "password": password }),
                )
                .await?;
            println!(
                "{} has a new password; their sessions have ended",
                text_of(&user, "email")
            );
            Ok(())
        }
        UserCommand::Code { tenant, email } => {
            let handle = tenant_handle(db, &tenant).await?;
            print_code(&handle, &tenant, &email).await
        }
        UserCommand::ResetSecondStep { tenant, email } => {
            let handle = tenant_handle(db, &tenant).await?;
            let account = identity::get_user(&handle, &email).await?.id;
            let had = xlarge_platform::second_step::reset(&handle, &email).await?;
            note_in_the_chain(
                &handle,
                &tenant,
                "auth.second_step_reset",
                serde_json::json!({ "account": account, "hadOne": had }),
            )
            .await?;
            if had {
                eprintln!(
                    "{email}'s authenticator app is gone and their sessions ended; their next sign-in sets one up."
                );
            } else {
                eprintln!("{email} had no authenticator app; their sessions ended.");
            }
            Ok(())
        }
        UserCommand::AgentToken { tenant, email } => {
            let handle = tenant_handle(db, &tenant).await?;
            let grant = identity::issue_agent_session(&handle, &email).await?;
            note_in_the_chain(
                &handle,
                &tenant,
                "identity.issue_agent_token",
                serde_json::json!({ "account": grant.user.id, "expiresAt": grant.expires_at }),
            )
            .await?;
            // Shown once, because the server keeps only a digest of it.
            println!("{}", grant.token);
            eprintln!(
                "an agent may now act for {} until {}. Every change it makes is \
                 recorded as theirs.",
                grant.user.email, grant.expires_at
            );
            Ok(())
        }
        UserCommand::Revoke { tenant, email } => {
            let (ctx, registry) = as_the_machine(db, store, &tenant).await?;
            registry
                .call(
                    &ctx,
                    "identity.revoke",
                    serde_json::json!({ "email": email }),
                )
                .await?;
            println!("every session of {email} has ended");
            Ok(())
        }
    }
}

/// Bring one workspace, or every one of them, up to this build's schema.
///
/// Every workspace in a single process, because two hundred workspaces is one
/// release's work and not two hundred commands an operator types. It stops at
/// the first workspace that refuses, so a release that cannot be applied
/// everywhere is not half applied and called done.
pub(crate) async fn schema_command(db: &Db, tenant: Option<String>, all: bool) -> Result<usize> {
    let keys: Vec<String> = match (all, tenant) {
        (true, _) => {
            // The registry is where the workspaces are written down, and a
            // database that has never been used has none yet.
            tenant::migrate(db).await?;
            // A deleted workspace is skipped, and the skip is the point: its
            // database is gone, and `DEFINE TABLE` on a database that is not
            // there makes it (measured on surrealdb 3.2.4). A pass over every
            // workspace used to raise every deleted one from the dead, with
            // its tables, and nothing would ever clean it up again because a
            // deleted record can never leave that state.
            tenant::list(db)
                .await?
                .into_iter()
                .filter(|t| {
                    t.state()
                        .map(|state| state != State::Deleted)
                        .unwrap_or(false)
                })
                .map(|t| t.key)
                .collect()
        }
        (false, Some(tenant)) => {
            // Naming one workspace asks the registry too. Without this, the
            // arm above refused to raise a deleted workspace and this one did
            // it instead: a per-workspace release loop, or a typo in
            // `--tenant`, ran `DEFINE TABLE` on a database that is not there
            // and so made it, with every table — while the `--all` pass goes
            // on skipping that key for ever and a deleted record can never
            // leave that state, so nothing would ever clean it up. The same
            // arm made `t_<anything>` out of a key nobody registered. Read
            // before any handle is opened, because opening one makes the
            // database as surely as writing to it does.
            tenant::migrate(db).await?;
            if tenant::get(db, &tenant).await?.state()? == State::Deleted {
                return Err(AppError::new("tenant.deleted").on_field("tenant"));
            }
            vec![tenant]
        }
        (false, None) => return Err(AppError::new("tenant.not_named").on_field("tenant")),
    };
    let mut total = 0;
    for key in &keys {
        let id = TenantId::parse(key.clone())?;
        let handle = db.tenant_as_server(&id).await?;
        let applied = bring_up_to_date(&handle).await?;
        // An existing workspace with no country moves onto Turkiye, and the
        // package loads in that same pass. The mark stays in the platform
        // and still does not rename a book (spec 186).
        mark_existing_and_load(db, &handle, key).await?;
        workspace::arrivals(db, &handle, key).await?;
        total += applied;
        if !all {
            println!("{applied} schema(s) applied to {}", id.database());
        }
    }
    if all {
        println!("{total} schema(s) applied over {} workspace(s)", keys.len());
    }
    Ok(total)
}

/// Walk one workspace's chain and say whether it adds up.
///
/// Opened straight, not through the door a request goes through. The door
/// asks whether a workspace is open for business, and reading the record of
/// what happened is a different question: a suspended workspace has had its
/// writes closed, often over a dispute, which is exactly when somebody wants
/// the chain checked — and the refusal told the operator to let writes back in
/// first, the opposite of the advice printed when a chain does not add up. An
/// exported workspace, kept for archiving, could never have it checked at all,
/// because the lifecycle lets that state out to nothing but deletion.
/// Anybody with a copy of the database can run this, and should be able to: an
/// audit trail only its owner can check is not one.
///
/// Only a deleted workspace is refused, and the registry is read before any
/// handle is opened, because opening one makes the database that deletion took
/// away.
pub(crate) async fn audit_command(db: &Db, tenant: &str) -> Result<()> {
    tenant::migrate(db).await?;
    if tenant::get(db, tenant).await?.state()? == State::Deleted {
        return Err(AppError::new("tenant.deleted").on_field("tenant"));
    }
    let handle = db.tenant(&TenantId::parse(tenant)?).await?;
    println!("{}", audit_line(&handle).await?);
    Ok(())
}

async fn audit_line(handle: &xlarge_platform::db::Handle) -> Result<String> {
    match audit::verify(handle).await? {
        audit::Verdict::Whole { entries } => {
            let unit = if entries == 1 { "entry" } else { "entries" };
            let head = audit_head(entries, audit::head(handle).await?)?;
            Ok(format!("the chain is whole: {entries} {unit}, {head}"))
        }
        audit::Verdict::Changed { seq } => Err(AppError::new("audit.changed").with("seq", seq)),
        audit::Verdict::Broken { seq, expected } => Err(AppError::new("audit.broken")
            .with("seq", seq)
            .with("expected", expected)),
    }
}

fn audit_head(entries: usize, head: Option<audit::Entry>) -> Result<String> {
    // Verification numbers entries from one. A different end means the
    // chain moved between verification and the head read.
    match (entries, head) {
        (0, None) => Ok("no head".to_owned()),
        (1.., Some(entry)) if usize::try_from(entry.seq) == Ok(entries) => {
            Ok(format!("head #{} {}", entry.seq, entry.hash))
        }
        _ => Err(AppError::new("db.conflict")),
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

/// Ask for a sign-in code and show it. In production this is the operator's
/// recovery path for someone whose e-mail is not arriving; in development it is
/// how anyone gets in at all.
pub(crate) async fn print_code(
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    email: &str,
) -> Result<()> {
    match identity::request_code(handle, email).await? {
        Some(code) => {
            // A way in, handed out. The chain says to which account, by its id
            // (spec 014), and when; never the code itself.
            note_in_the_chain(
                handle,
                tenant,
                "identity.issue_code",
                serde_json::json!({ "account": code.user }),
            )
            .await?;
            println!(
                "sign-in code for {}: {} (good for {} minutes)",
                code.email,
                code.code,
                identity::CODE_MINUTES
            );
            Ok(())
        }
        None => Err(AppError::not_found("identity.user_not_found").with("email", email)),
    }
}

/// One line from standard input, for a secret that should not be in a command.
pub(crate) fn read_line() -> Result<String> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|err| {
        tracing::error!(error = %err, "could not read from standard input");
        AppError::new("cli.no_input")
    })?;
    Ok(line.trim().to_string())
}

/// The one account a throwaway database is given, so that a developer and a
/// browser test have a way in.
///
/// Only ever for an in-memory database, which is empty at every boot and gone
/// at exit. `XLARGE_DEV_PASSWORD` says what the password is; without it one is
/// drawn at random and written to the log, so there is no password in this
/// source file and none compiled into a release.
pub const DEVELOPER_EMAIL: &str = "dev@localhost";

pub(crate) async fn seed_developer(db: &Db, record: &Tenant) -> Result<()> {
    let password = std::env::var("XLARGE_DEV_PASSWORD").unwrap_or_else(|_| {
        let drawn = xlarge_platform::ids::new_id();
        tracing::warn!(password = drawn, "no XLARGE_DEV_PASSWORD; one was drawn");
        drawn
    });
    let handle = db.tenant(&record.id()?).await?;
    let user = identity::create_user(
        &handle,
        NewUser {
            email: DEVELOPER_EMAIL.to_string(),
            name: "Developer".to_string(),
            role: Role::Owner,
            password: Some(password),
        },
    )
    .await?;
    tracing::warn!(user = user.email, "throwaway database, throwaway account");
    Ok(())
}
