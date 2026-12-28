//! The walks of the boot and the operator's commands: people, closed workspaces, refusals, arguments.
#![cfg(test)]

use super::*;

#[test]
fn serve_listens_on_loopback_by_default() {
    let cli = Cli::try_parse_from(["xlarge-server", "serve"]).expect("serve");
    let Command::Serve { listen, .. } = cli.command else {
        panic!("expected serve");
    };
    assert_eq!(listen, std::net::Ipv4Addr::LOCALHOST);
}

#[test]
fn serve_accepts_an_ipv4_or_ipv6_address() {
    for address in ["0.0.0.0", "::1", "::"] {
        let cli = Cli::try_parse_from(["xlarge-server", "serve", "--listen", address])
            .expect("an IP address");
        let Command::Serve { listen, .. } = cli.command else {
            panic!("expected serve");
        };
        assert_eq!(listen.to_string(), address);
    }
}

#[test]
fn serve_refuses_a_name_in_place_of_an_ip_address() {
    let Err(error) = Cli::try_parse_from(["xlarge-server", "serve", "--listen", "localhost"])
    else {
        panic!("accepted a host name");
    };
    assert!(error.to_string().contains("--listen"), "{error}");
}

#[test]
fn a_release_build_refuses_a_clock_that_is_not_the_wall_s() {
    let refused = clock_setting(31, true).expect_err("a release build a month ahead");
    assert_eq!(refused.code, "server.clock_ahead_in_a_release_build");
    assert!(matches!(
        clock_setting(0, true),
        Ok(xlarge_platform::clock::Clock::System)
    ));
    let ahead = clock_setting(31, false).expect("a development build may");
    let days = (ahead.now() - chrono::Utc::now()).num_days();
    assert!((30..=31).contains(&days), "{days} days ahead");
}

/// The operator's command takes a person's authenticator app away, ends
/// their sessions and is in the chain, naming the account and never a
/// secret (spec 031).
#[tokio::test]
async fn the_operator_takes_an_authenticator_app_away_in_the_chain() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    user_command(
        &db,
        &store,
        UserCommand::Invite {
            tenant: "acme".into(),
            email: "p1@example.com".into(),
            name: None,
            role: Role::Owner,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::set_password(&handle, "p1@example.com", "a long enough password").await?;
    let key = xlarge_platform::second_step::Key::generate();
    let (held, _) = identity::sign_in_for_a_second_step(
        &handle,
        "p1@example.com",
        identity::Credential::Password("a long enough password"),
    )
    .await;
    let held = held?;
    let shown = xlarge_platform::second_step::setup(&handle, &key, &held.token, "XL").await?;
    assert!(shown.link.contains("secret="));
    let account = identity::get_user(&handle, "p1@example.com").await?.id;
    let session = identity::sign_in(&handle, "p1@example.com", "a long enough password")
        .await?
        .token;

    user_command(
        &db,
        &store,
        UserCommand::ResetSecondStep {
            tenant: "acme".into(),
            email: "p1@example.com".into(),
        },
    )
    .await?;
    assert!(
        identity::authenticate(&handle, &session).await.is_err(),
        "their sessions end"
    );
    let entries = audit::all(&handle).await?;
    let reset = entries
        .iter()
        .find(|entry| entry.action == "auth.second_step_reset")
        .expect("in the chain");
    assert_eq!(
        reset.input.as_ref().expect("input")["account"],
        account.as_str()
    );
    let secret = shown.link.split("secret=").nth(1).unwrap_or_default();
    let secret = secret.split('&').next().unwrap_or_default();
    assert!(
        !serde_json::to_string(&entries)
            .expect("text")
            .contains(secret),
        "no secret in the chain"
    );
    Ok(())
}

#[tokio::test]
async fn what_the_command_line_does_to_people_is_in_the_chain() -> Result<()> {
    // Six writes from the command line, a promotion to owner among them,
    // used to leave a chain that said nothing had happened.
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    user_command(
        &db,
        &store,
        UserCommand::Invite {
            tenant: "acme".into(),
            email: "p1@example.com".into(),
            name: None,
            role: Role::Staff,
        },
    )
    .await?;
    user_command(
        &db,
        &store,
        UserCommand::Role {
            tenant: "acme".into(),
            email: "p1@example.com".into(),
            to: Role::Owner,
        },
    )
    .await?;
    user_command(
        &db,
        &store,
        UserCommand::Password {
            tenant: "acme".into(),
            email: "p1@example.com".into(),
            password: Some("a long enough password".into()),
        },
    )
    .await?;

    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let entries = audit::all(&handle).await?;
    let actions: Vec<&str> = entries.iter().map(|entry| entry.action.as_str()).collect();
    assert_eq!(
        actions,
        [
            "identity.invite",
            "identity.issue_code",
            "identity.set_role",
            "identity.set_password"
        ]
    );
    assert!(
        entries
            .iter()
            .all(|entry| entry.kind == "operator" && entry.actor == "operator"),
        "the operator at the command line, named"
    );
    let password = entries.last().expect("the password entry");
    assert!(
        !password
            .input
            .as_ref()
            .expect("input")
            .to_string()
            .contains("a long enough password"),
        "{:?}",
        password.input
    );
    assert!(audit::verify(&handle).await?.is_whole());
    Ok(())
}

#[tokio::test]
async fn the_server_refuses_to_answer_for_a_suspended_tenant() -> Result<()> {
    let db = Db::in_memory().await?;
    provision(&db, acme()).await?;
    tenant::set_state(&db, "acme", State::Suspended).await?;

    let id = TenantId::parse("acme")?;
    let err = resolve_served_tenant(&db, &id)
        .await
        .expect_err("a suspended tenant is not served");
    assert_eq!(err.code, "tenant.not_served");
    assert_eq!(err.status, 403);
    Ok(())
}

/// Reading the record of what happened is not serving a request, and the
/// auditor used to go through the door that answers requests. A suspended
/// workspace — writes closed, which is exactly when somebody asks what
/// happened — could not have its chain checked until somebody let writes
/// back in, and an exported one, archived for keeping, could never have it
/// checked at all: the lifecycle lets that state out to nothing but
/// deletion.
#[tokio::test]
async fn the_chain_of_a_closed_workspace_can_still_be_checked() -> Result<()> {
    let db = Db::in_memory().await?;
    provision(&db, acme()).await?;

    tenant::set_state(&db, "acme", State::Suspended).await?;
    audit_command(&db, "acme").await?;
    // And the server still refuses to answer for it: a chain that can be
    // read is not a workspace that is open.
    assert_eq!(
        resolve_served_tenant(&db, &TenantId::parse("acme")?)
            .await
            .expect_err("a suspended workspace is still not served")
            .code,
        "tenant.not_served"
    );

    // Taken out whole, the last stop before deletion. Its database and its
    // chain are both still there.
    tenant::set_state(&db, "acme", State::Exported).await?;
    audit_command(&db, "acme").await?;

    // A workspace that is gone has no chain to read, and asking for one
    // does not make its database again.
    tenant::delete(&db, &Store::in_memory(), "acme").await?;
    let why = audit_command(&db, "acme")
        .await
        .expect_err("a workspace that is gone");
    assert_eq!(why.code, "tenant.deleted");
    assert_eq!(why.field.as_deref(), Some("tenant"));
    assert_eq!(
        tables_in(&db, "acme").await,
        0,
        "asking for the chain of a deleted workspace made its database again"
    );
    Ok(())
}

#[tokio::test]
async fn a_server_waits_for_a_workspace_that_has_not_been_made_yet() -> Result<()> {
    // The guide starts the server first and creates the workspace with a
    // command that runs inside it. A server that stopped here could not be
    // reached to run that command: `docker compose up` left a container
    // restarting for ever, and the documented first run could not be
    // finished at all.
    let tries = std::cell::Cell::new(0);
    let record = wait_for_the_workspace(
        || {
            tries.set(tries.get() + 1);
            let made_by_now = tries.get() > 2;
            async move {
                if made_by_now {
                    Ok(Tenant {
                        key: "acme".into(),
                        name: "Acme".into(),
                        state: State::Active.to_string(),
                        timezone: "Europe/Istanbul".into(),
                        base_currency: "TRY".into(),
                        country: None,
                        demo_pending: None,
                        version: 1,
                    })
                } else {
                    Err(AppError::not_found("tenant.not_found").with("tenant", "acme"))
                }
            }
        },
        || false,
        Duration::ZERO,
    )
    .await?;
    assert_eq!(record.key, "acme");
    assert_eq!(
        tries.get(),
        3,
        "it looked again until the workspace was there"
    );
    Ok(())
}

#[tokio::test]
async fn a_server_does_not_wait_for_a_workspace_somebody_closed() -> Result<()> {
    // Waiting is only for the one refusal a command inside this container
    // can undo. A closed workspace is a decision, and a server that sat
    // waiting on it would say nothing about why it never came up.
    let err = wait_for_the_workspace(
        || async {
            Err(AppError::forbidden("tenant.not_served")
                .with("tenant", "acme")
                .with("state", "suspended"))
        },
        || false,
        Duration::ZERO,
    )
    .await
    .expect_err("a closed workspace stops the server");
    assert_eq!(err.code, "tenant.not_served");
    Ok(())
}

#[tokio::test]
async fn maintenance_is_rechecked_while_a_restore_is_suspended() {
    let waiting = std::cell::Cell::new(true);
    let err = wait_for_the_workspace(
        || async { Err(AppError::forbidden("tenant.not_served").with("state", "suspended")) },
        || waiting.replace(false),
        Duration::ZERO,
    )
    .await
    .expect_err("the suspension outlasted maintenance");
    assert!(!waiting.get());
    assert_eq!(err.code, "tenant.not_served");
}

#[tokio::test]
async fn a_throwaway_database_registers_the_tenant_it_is_asked_to_serve() -> Result<()> {
    // Nothing survives a restart here, so a command could not have done it.
    let db = Db::in_memory().await?;
    let id = TenantId::parse("dev")?;
    let record = resolve_served_tenant(&db, &id).await?;
    assert_eq!(record.key, "dev");
    assert!(record.state()?.serves_requests());
    Ok(())
}

#[tokio::test]
async fn listing_a_database_that_has_never_been_used_is_not_an_error() -> Result<()> {
    // A fresh install runs this before anything has been created, and it
    // has to answer "nothing yet" rather than fail.
    let db = Db::in_memory().await?;
    tenant_command(&db, &Store::in_memory(), TenantCommand::List).await?;
    assert!(tenant::list(&db).await?.is_empty());
    Ok(())
}

#[test]
fn a_refusal_an_operator_can_act_on_names_the_command_to_run() {
    let err = AppError::not_found("tenant.not_found").with("tenant", "acme");
    let advice = hint(&err).expect("this one has advice");
    assert!(
        advice.contains("xlarge-server admin tenant create --tenant acme"),
        "{advice}"
    );
    // Codes nobody can act on say nothing rather than guess.
    assert_eq!(hint(&AppError::internal("db.unexpected")), None);
}

#[test]
fn a_state_that_is_not_a_state_is_refused_with_the_list() {
    let err = parse_state("retired").expect_err("not a state");
    assert!(err.contains("prospect"), "{err}");
    assert_eq!(parse_state("suspended"), Ok(State::Suspended));
}

/// The recipe and the binary name the evaluation subcommand the same way
/// (spec 148, 7a). `just eval-148` passed `eval-148` while clap, reading
/// `Eval148`, had made `eval148`: a person running it got "unrecognized subcommand".
/// The recipe's own word is read from `stack.just` and parsed through the
/// Cli, so the two cannot drift apart again.
#[test]
fn the_eval_recipe_names_a_subcommand_the_binary_knows() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let justfile = std::fs::read_to_string(root.join("stack.just")).expect("stack.just");
    let block = justfile
        .split("\n[group(")
        .find(|block| block.contains("\neval-148 model:"))
        .expect("the eval-148 recipe");
    let invocation = block
        .split("--bin xlarge-server")
        .nth(1)
        .expect("the recipe runs the binary")
        .replace('\\', " ");
    let mut words = invocation.split_whitespace();
    assert_eq!(
        words.next(),
        Some("--"),
        "the binary's own arguments come after `--`"
    );
    let subcommand = words.next().expect("the recipe names a subcommand");

    // `--help` stops the parse at DisplayHelp, which is what proves clap
    // knows the name; an unknown subcommand would be InvalidSubcommand.
    let err = match Cli::try_parse_from(["xlarge-server", subcommand, "--help"]) {
        Ok(_) => panic!("help ends the parse rather than starting a run"),
        Err(err) => err,
    };
    assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp, "{err}");
    assert!(
        err.to_string()
            .contains(&format!("xlarge-server {subcommand}")),
        "{err}"
    );
}

/// The run the recipe builds parses as that run, with every argument in the
/// place the binary expects. No provider is called: parsing stops at the Cli.
#[test]
fn the_eval_run_the_recipe_builds_parses() {
    let cli = Cli::try_parse_from([
        "xlarge",
        "eval-148",
        "--model",
        "a-model",
        "--url",
        "https://example.invalid/v1",
        "--key-file",
        "/run/secrets/eval-key",
        "--out",
        "docs/evaluations/148-a-model-2026-10-25.json",
        "--budget-usd",
        "1.25",
    ])
    .expect("the recipe's arguments parse");
    match cli.command {
        Command::Eval148 {
            model,
            url,
            key_file,
            out,
            budget_usd,
            limit,
            pause_ms,
        } => {
            assert_eq!(model, "a-model");
            assert_eq!(url, "https://example.invalid/v1");
            assert_eq!(key_file, PathBuf::from("/run/secrets/eval-key"));
            assert_eq!(
                out,
                PathBuf::from("docs/evaluations/148-a-model-2026-10-25.json")
            );
            assert_eq!(budget_usd.as_deref(), Some("1.25"));
            assert_eq!(limit, None);
            assert_eq!(pause_ms, 1500);
        }
        _ => panic!("that is not an eval run"),
    }
}
