use super::*;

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

/// A text field of an action's answer.
pub(crate) fn text_of(value: &serde_json::Value, field: &str) -> String {
    value[field].as_str().unwrap_or_default().to_string()
}

/// A command's write, made; or nothing, once the terminal has been told that it
/// waits: a change the owner put behind an approval has not happened yet.
pub(crate) async fn made(
    registry: &xlarge_platform::registry::Registry,
    ctx: &Ctx,
    action: &str,
    input: serde_json::Value,
) -> Result<Option<serde_json::Value>> {
    let did = registry.dispatch(ctx, action, input).await?;
    if let Some(requests) = did.approval {
        println!("{action} waits for an approval and is not done yet: request {requests}");
        return Ok(None);
    }
    Ok(Some(did.answer))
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
            let Some(user) = made(
                &registry,
                &ctx,
                "identity.invite",
                serde_json::json!({
                    "name": name.unwrap_or_else(|| email.clone()),
                    "email": email,
                    "role": role.as_str(),
                }),
            )
            .await?
            else {
                return Ok(());
            };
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
            let Some(user) = made(
                &registry,
                &ctx,
                "identity.set_role",
                serde_json::json!({ "email": email, "role": to.as_str() }),
            )
            .await?
            else {
                return Ok(());
            };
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
            let Some(user) = made(
                &registry,
                &ctx,
                "identity.set_password",
                serde_json::json!({ "email": email, "password": password }),
            )
            .await?
            else {
                return Ok(());
            };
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
            if made(
                &registry,
                &ctx,
                "identity.revoke",
                serde_json::json!({ "email": email }),
            )
            .await?
            .is_none()
            {
                return Ok(());
            }
            println!("every session of {email} has ended");
            Ok(())
        }
    }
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
