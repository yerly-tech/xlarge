use serde::Deserialize;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity::{self, Role};
use crate::registry::{ActionDef, ActionKind};
use crate::second_step;

use super::shared::{ById, PERSON, guard_passkey_authority, guard_password, out, read};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnPassword {
    password: String,
}

/// A code from the person's own app (spec 035). Named so that the chain
/// hides it, as it hides a password.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppCode {
    app_code: String,
}

/// A person proving themselves again before a sensitive act (spec 178, task
/// 3): their password, or a code from their app.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StepUp {
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    app_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasskeyName {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasskeyRegistration {
    ceremony: String,
    response: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasskeyRename {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasskeyFor {
    account: String,
    id: String,
}

/// The person a session is, read again, and the session itself: a person's
/// own second step is theirs to change and no agent's (spec 035).
async fn the_person_signed_in(ctx: &Ctx) -> Result<(identity::User, String)> {
    crate::lending::the_person_s_own(ctx)?;
    let session = ctx
        .principal()
        .session
        .clone()
        .ok_or_else(|| AppError::forbidden("agent.person_only"))?;
    let me = identity::get_by_id(ctx.handle(), &ctx.principal().user).await?;
    Ok((me, session))
}

/// The places this person is signed in (spec 037): their people's sessions,
/// newest first, which one is this, and the device as two words a
/// screen translates. An agent's session, a stream's ticket and a sign-in
/// waiting for its second step are not places.
async fn my_sessions(ctx: &Ctx) -> Result<Vec<serde_json::Value>> {
    let here = ctx.principal().session.clone().unwrap_or_default();
    let sessions = identity::sessions_of(ctx.handle(), &ctx.principal().user).await?;
    Ok(sessions
        .into_iter()
        .filter(|session| session.kind == "person")
        .map(|session| {
            let (browser, system) = session
                .device
                .as_deref()
                .and_then(|device| device.split_once('/'))
                .unwrap_or(("unknown", "unknown"));
            serde_json::json!({
                "id": session.id,
                "browser": browser,
                "system": system,
                "createdAt": session.created_at,
                "lastUsedAt": session.last_used_at,
                "expiresAt": session.expires_at,
                "here": session.id == here,
                "elsewhere": session.id != here,
            })
        })
        .collect())
}

pub(super) fn passkeys() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "auth.passkeys",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "List your own passkeys by name and creation and last-use times",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let (_, session) = the_person_signed_in(&ctx).await?;
                    out(&crate::passkey::list_registered(ctx.handle(), &session).await?)
                })
            },
        },
        ActionDef {
            name: "auth.passkey_register",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Start adding a named passkey after proving yourself recently",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: PasskeyName = read(input)?;
                    let (_, session) = the_person_signed_in(&ctx).await?;
                    let origin = crate::passkey::CanonicalOrigin::for_tenant(ctx.handle())?;
                    out(&crate::passkey::start_registration(
                        ctx.handle(),
                        &session,
                        &origin,
                        &args.name,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "auth.passkey_register_finish",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Verify and add the passkey from a registration ceremony",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: PasskeyRegistration = read(input)?;
                    let (_, session) = the_person_signed_in(&ctx).await?;
                    let response = read(args.response)?;
                    let origin = crate::passkey::CanonicalOrigin::for_tenant(ctx.handle())?;
                    ctx.remember(&serde_json::json!({
                        "account": ctx.principal().user,
                        "session": session.clone(),
                    }));
                    out(&crate::passkey::finish_registration(
                        ctx.handle(),
                        &session,
                        &args.ceremony,
                        &response,
                        &origin,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "auth.passkey_rename",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Rename one of your own passkeys without changing its sessions",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: PasskeyRename = read(input)?;
                    let (_, session) = the_person_signed_in(&ctx).await?;
                    ctx.remember(&serde_json::json!({
                        "account": ctx.principal().user,
                        "session": session.clone(),
                        "passkey": args.id.clone(),
                    }));
                    out(&crate::passkey::rename_registered(
                        ctx.handle(),
                        &session,
                        &args.id,
                        &args.name,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "auth.passkey_revoke",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Revoke one of your own passkeys and end only its sessions",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    let (_, session) = the_person_signed_in(&ctx).await?;
                    ctx.remember(&serde_json::json!({
                        "account": ctx.principal().user,
                        "session": session.clone(),
                        "passkey": args.id.clone(),
                    }));
                    out(
                        &crate::passkey::revoke_registered(ctx.handle(), &session, &args.id)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "identity.passkeys",
            permission: "identity.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "See another person's passkey names and timestamps, within your authority",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    let target = identity::get_by_id(ctx.handle(), &args.id).await?;
                    guard_passkey_authority(&ctx, &target)?;
                    out(&crate::passkey::list_for_account(ctx.handle(), &target.id).await?)
                })
            },
        },
        ActionDef {
            name: "identity.passkey_revoke",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Revoke another person's passkey within your authority, never add one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: PasskeyFor = read(input)?;
                    let target = identity::get_by_id(ctx.handle(), &args.account).await?;
                    guard_passkey_authority(&ctx, &target)?;
                    ctx.remember(&serde_json::json!({
                        "account": target.id.clone(),
                        "session": ctx.principal().session.clone(),
                        "passkey": args.id.clone(),
                    }));
                    out(
                        &crate::passkey::revoke_for_account(ctx.handle(), &target.id, &args.id)
                            .await?,
                    )
                })
            },
        },
    ]
}

pub(super) fn sessions_digest_language() -> Vec<ActionDef> {
    vec![
        ActionDef {
            // Where I am signed in (spec 037): my own sessions, by the
            // session that asks, with the device in this product's words.
            name: "auth.sessions",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Where you are signed in: each device, when it opened and was last used",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&my_sessions(&ctx).await?) }),
        },
        // The owner looking without changing (spec 131): on this session
        // every write is refused but switching back, and none is drawn.
        ActionDef {
            name: "auth.digest",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether you want the figures mail, and how often",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    Ok(serde_json::json!({ "digest": crate::digest::get(&ctx).await? }))
                })
            },
        },
        ActionDef {
            name: "auth.set_digest",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Turn your own figures mail off, or to every day or every week",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let choice: crate::digest::Choice = crate::wire::read(input)?;
                    let digest = crate::digest::set(&ctx, &choice.digest).await?;
                    out(&serde_json::json!({ "id": ctx.principal().user, "digest": digest }))
                })
            },
        },
        // The language a person reads in, and their workspace's (spec 210,
        // Design 3): theirs first, then the workspace's, then the device's.
        ActionDef {
            name: "auth.language",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The language you chose and the one your workspace chose, each a tag or none",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&crate::language::chosen(&ctx).await?) })
            },
        },
        ActionDef {
            name: "auth.set_language",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Choose the language you read in, or clear it to follow your workspace and device",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let choice: crate::language::Choice = crate::wire::read(input)?;
                    let language =
                        crate::language::set_own(&ctx, choice.language.as_deref()).await?;
                    out(&serde_json::json!({ "id": ctx.principal().user, "language": language }))
                })
            },
        },
        ActionDef {
            name: "tenant.set_language",
            permission: "tenant.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Choose the language the workspace's people read in until they choose their own, or clear it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let choice: crate::language::Choice = crate::wire::read(input)?;
                    let language =
                        crate::language::set_workspace(&ctx, choice.language.as_deref()).await?;
                    out(&serde_json::json!({ "language": language }))
                })
            },
        },
        ActionDef {
            name: "auth.send_digest",
            permission: "auth.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send the figures mail to the people who asked for it today",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let sent = crate::digest::send_due(&ctx).await?;
                    let answer = serde_json::json!({ "sent": sent });
                    if sent == 0 {
                        Ok(crate::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
                })
            },
        },
        ActionDef {
            name: "auth.viewing",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether this session looks without changing, and whether this person may",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    Ok(serde_json::json!({
                        "viewOnly": ctx.principal().view_only,
                        "mayLook": ctx.role() == Role::Owner,
                    }))
                })
            },
        },
        ActionDef {
            name: "auth.view_only",
            // The owner's alone, asked in the code: an `auth` action takes an
            // `auth` permission.
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The owner looks without changing on this session: every screen without its buttons, every write refused",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { crate::notes::view_only(&ctx, true).await })
            },
        },
        ActionDef {
            name: crate::registry::CHANGE_AGAIN,
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The owner goes back to changing on this session",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { crate::notes::view_only(&ctx, false).await })
            },
        },
    ]
}

pub(super) fn sessions_and_second_step() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "auth.session",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One of the places you are signed in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    my_sessions(&ctx)
                        .await?
                        .into_iter()
                        .find(|session| session["id"] == args.id.as_str())
                        .ok_or_else(|| AppError::not_found("auth.no_such_session"))
                })
            },
        },
        ActionDef {
            // Mine alone: the session names its person, never what was typed.
            name: "auth.end_session",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Sign out one of the places you are signed in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    identity::end_own_session(ctx.handle(), &ctx.principal().user, &args.id)
                        .await?;
                    out(&serde_json::json!({ "id": args.id, "ended": true }))
                })
            },
        },
        ActionDef {
            // Every other place, never the one that asked.
            name: "auth.end_other_sessions",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Sign out everywhere else, staying signed in here",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let here = ctx
                        .principal()
                        .session
                        .clone()
                        .ok_or_else(|| AppError::forbidden("auth.no_session_here"))?;
                    identity::end_other_sessions(ctx.handle(), &ctx.principal().user, &here)
                        .await?;
                    out(&serde_json::json!({ "kept": here }))
                })
            },
        },
        ActionDef {
            // Changing your own password is signing in, not administering a
            // workspace, so it lives with the door rather than with the people:
            // that is what lets anybody signed in do it for themselves, and
            // nobody do it for somebody else.
            name: "auth.change_password",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change your own password",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: OwnPassword = read(input)?;
                    guard_password(ctx.handle(), &args.password).await?;
                    // Their own, by the session rather than by what was typed:
                    // an e-mail in the request would be somebody else's to name.
                    let user =
                        identity::choose_password(ctx.handle(), ctx.principal(), &args.password)
                            .await?;
                    out(&user)
                })
            },
        },
        ActionDef {
            // Proving it is still you, before a sensitive act (spec 178, task
            // 3). A password or a code from the app, entered on this session,
            // and the next ten minutes need no second asking.
            name: "auth.step_up",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Enter your password or a code from your app again before a sensitive act",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: StepUp = read(input)?;
                    let me = ctx.principal().user.clone();
                    let session = ctx
                        .principal()
                        .session
                        .clone()
                        .ok_or_else(|| AppError::forbidden("auth.no_session_here"))?;
                    let now = ctx.now();
                    let proved = match (args.password.as_deref(), args.app_code.as_deref()) {
                        (Some(password), _) if !password.is_empty() => {
                            identity::password_matches(ctx.handle(), &me, password).await?
                        }
                        (_, Some(code)) if !code.trim().is_empty() => {
                            second_step::code_matches(ctx.handle(), &me, code, now).await?
                        }
                        _ => {
                            return Err(AppError::new("field.required").on_field("password"));
                        }
                    };
                    if !proved {
                        return Err(AppError::unauthorized("identity.bad_credentials"));
                    }
                    identity::prove(ctx.handle(), &session, now).await?;
                    out(&serde_json::json!({
                        "proven": true,
                        "until": (now + chrono::Duration::minutes(identity::STEP_UP_MINUTES))
                            .to_rfc3339(),
                    }))
                })
            },
        },
        ActionDef {
            // One's own account, by the session (spec 014): the privacy page promises it, and nobody may do it for
            // anybody else, which is why it is `auth.own` and names nobody.
            name: "auth.delete_account",
            permission: "auth.own",
            kind: ActionKind::Write,
            // It cannot be undone, so a person is asked first and an agent has
            // to surface the question.
            confirm: true,
            script_safe: false,
            summary: "Delete your own account",
            personal: PERSON,
            handler: |ctx, _input| {
                Box::pin(async move {
                    // An owner's delegations end with the account, each lapse
                    // in the chain, as a closing writes them.
                    let ending =
                        identity::delegations_held_for(ctx.handle(), &ctx.principal().user).await?;
                    identity::delete_account(ctx.handle(), &ctx.principal().user).await?;
                    super::people::note_delegations_ended(&ctx, ending).await?;
                    out(&serde_json::json!({ "deleted": true }))
                })
            },
        },
        ActionDef {
            // One's own second step (spec 035), by the session: whether this
            // server keeps apps, whether theirs is on, and whether it must
            // stay on.
            name: "auth.second_step",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether you sign in with a code from an app",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&second_step::own(ctx.handle(), &ctx.principal().user).await?)
                })
            },
        },
        ActionDef {
            // The QR code and the link of an app being set up, the same until
            // its first right code. A read, so the secret in them never
            // reaches the chain; never an agent's.
            name: "auth.second_step_setup",
            permission: "auth.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The QR code an authenticator app scans to set itself up for you",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let (me, session) = the_person_signed_in(&ctx).await?;
                    out(&second_step::setup_own(ctx.handle(), &me, &session).await?)
                })
            },
        },
        ActionDef {
            name: "auth.second_step_on",
            permission: "auth.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep the app you set up, with its first code: from your next sign-in it asks for a code from the app, and your other sessions end",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: AppCode = read(input)?;
                    let (me, session) = the_person_signed_in(&ctx).await?;
                    second_step::turn_on(ctx.handle(), &me, &session, &args.app_code, ctx.now())
                        .await?;
                    out(&second_step::own(ctx.handle(), &me.id).await?)
                })
            },
        },
        ActionDef {
            name: "auth.second_step_off",
            permission: "auth.own",
            kind: ActionKind::Write,
            // Signing in with one step again: asked first.
            confirm: true,
            script_safe: false,
            summary: "Stop asking for a code from your app when you sign in, with a current code from it; your other sessions end",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: AppCode = read(input)?;
                    let (me, session) = the_person_signed_in(&ctx).await?;
                    second_step::turn_off(ctx.handle(), &me, &session, &args.app_code, ctx.now())
                        .await?;
                    out(&second_step::own(ctx.handle(), &me.id).await?)
                })
            },
        },
    ]
}
