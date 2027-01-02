use serde::Deserialize;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity::{self, NewUser, Role};
use crate::page::Page;
use crate::registry::{ActionDef, ActionKind};
use crate::second_step;

use super::grants::{delegate, give, note_delegation, person_for_the_screen, recall, take};
use super::shared::{
    ById, PERSON, asked_first, guard_authority, guard_password, guard_way_in, out, read,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invite {
    email: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    role: Option<Role>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetRole {
    email: String,
    role: Role,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewCompany {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Who {
    email: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Password {
    email: String,
    password: String,
}

/// The owner's requirement, as their screen changes it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Requiring {
    required: Option<bool>,
    version: i64,
}

/// Spec 037: the modules one person may open.
#[derive(Deserialize)]
struct Narrowing {
    email: String,
    /// None opens every module again.
    #[serde(default)]
    modules: Option<Vec<String>>,
}

/// The changes to people a workspace may put behind a second person's yes
/// (spec 037): a role changed, an account closed (somebody who leaves), a
/// person's modules narrowed or widened. The owner opts in by giving one a
/// tier on the approvals screen; with none, each happens at once, as before.
pub const ROLE_CHANGE: &str = "identity.role_change";
pub const ACCOUNT_CLOSED: &str = "identity.account_closed";
pub const MODULE_ACCESS: &str = "identity.module_access";

/// The work each runs in the approving transaction, the same writes the
/// actions make: a role or an account changed ends every session the person
/// holds, an owner who is closed or stops being one ends every delegation that
/// named them (spec 149) and what they hold of other accounts, and the
/// database's own rules (the last owner, a leader never narrowed) refuse it
/// there as they do here.
/// What cannot join the transaction, the chain's lapses and the closed
/// account's mail grant, `approvals.decide` writes once it commits.
pub fn sensitive_effects() -> Vec<crate::approval::EffectDef> {
    vec![
        crate::approval::EffectDef {
            action: "identity.set_role",
            subject: ROLE_CHANGE,
            summary: "Change a person's role and end the sessions they hold",
            body: concat!(
                "
                LET $who = type::record('app_user', $about);
                LET $acting = [$asker, $decider];
                LET $becomes = $input.role;
                ",
                identity::end_ways_in_of_the_old_role!(),
                "
                UPDATE type::record('app_user', $about) SET role = $input.role,
                    modules = IF $input.role IN ['owner', 'manager'] THEN NONE ELSE modules END,
                    delegation = IF $input.role = 'manager' THEN delegation ELSE NONE END,
                    version += 1;
                IF $input.role != 'owner' {
                    UPDATE app_user SET delegation = NONE, version += 1
                        WHERE delegation.owner = $about;
                };
                IF $was = 'owner' AND $input.role != 'owner' {",
                identity::end_what_a_former_owner_holds!(),
                "};
            "
            ),
            stopped: "",
        },
        crate::approval::EffectDef {
            action: "identity.disable",
            subject: ACCOUNT_CLOSED,
            summary: "Close a person's account and end the sessions they hold",
            body: concat!(
                "
                LET $who = type::record('app_user', $about);
                LET $acting = [$asker, $decider];
                UPDATE type::record('app_user', $about) SET state = 'disabled', version += 1;
                UPDATE session SET revoked_at = time::now()
                    WHERE user = $who AND revoked_at IS NONE;
                UPDATE app_user SET delegation = NONE, version += 1
                    WHERE delegation.owner = $about;
                IF (SELECT VALUE role FROM $who)[0] = 'owner' {",
                identity::end_what_a_former_owner_holds!(),
                "};
            "
            ),
            stopped: "",
        },
        crate::approval::EffectDef {
            action: "identity.set_modules",
            subject: MODULE_ACCESS,
            summary: "Let a person open only the chosen modules, or every module again",
            body: "
                UPDATE type::record('app_user', $about)
                    SET modules = $input.modules ?? NONE, version += 1;
            ",
            stopped: "",
        },
    ]
}

/// What the owner's screen shows: the requirement, and whether this server
/// keeps apps at all.
async fn requirement_shown(ctx: &Ctx) -> Result<serde_json::Value> {
    out(&serde_json::json!({
        "requirement": second_step::requirement(ctx.handle()).await?,
        "offered": second_step::key().is_some(),
    }))
}

/// One module opened to one person or closed to them, named as the
/// explainer's rows are: `<person>#<module>` (spec 037). Every module the
/// workspace has is no narrowing at all, and is kept as none.
async fn one_module(ctx: &Ctx, id: &str, open: bool) -> Result<serde_json::Value> {
    let (person, module) = id.split_once('#').ok_or_else(|| {
        AppError::new("identity.no_such_module")
            .with("module", id)
            .on_field("id")
    })?;
    let email = identity::get_by_id(ctx.handle(), person).await?.email;
    let before = narrowable(ctx, &email).await?;
    ctx.remember(&before);
    let module = of_the_workspace(ctx, vec![module.to_string()])?.remove(0);
    let mut reached: Vec<String> = before
        .modules
        .clone()
        .unwrap_or_else(|| ctx.workspace_modules());
    reached.retain(|key| *key != module);
    if open {
        reached.push(module);
    }
    reached.sort();
    if reached.is_empty() {
        return Err(AppError::new("identity.narrowed_to_nothing").on_field("modules"));
    }
    let modules = (reached != ctx.workspace_modules()).then_some(reached);
    let asked = serde_json::json!({ "email": email, "modules": modules });
    if let Some(waiting) =
        asked_first(ctx, MODULE_ACCESS, &before, "identity.set_modules", asked).await?
    {
        return Ok(waiting);
    }
    let user = identity::set_modules(ctx.handle(), &email, modules).await?;
    serde_json::to_value(&user).map_err(|_| AppError::internal("action.bad_output"))
}

/// The person to narrow, when the caller may: an owner or a manager, and only
/// somebody below them — a leader is never narrowed (decided 2026-10-08).
async fn narrowable(ctx: &Ctx, email: &str) -> Result<identity::User> {
    if !matches!(ctx.role(), Role::Owner | Role::Manager) {
        return Err(AppError::forbidden("identity.only_leaders_narrow"));
    }
    let person = identity::get_user(ctx.handle(), email).await?;
    if matches!(person.role()?, Role::Owner | Role::Manager) {
        return Err(AppError::new("identity.leaders_are_not_narrowed").on_field("modules"));
    }
    Ok(person)
}

/// The modules named, each one this workspace has; a platform screen is no
/// module and is never closed.
fn of_the_workspace(ctx: &Ctx, modules: Vec<String>) -> Result<Vec<String>> {
    let mut kept = Vec::new();
    for module in modules {
        let module = module.trim().to_string();
        if crate::entitlement::is_platform(&module) || !ctx.workspace_has(&module) {
            return Err(AppError::new("identity.no_such_module")
                .with("module", &module)
                .on_field("modules"));
        }
        kept.push(module);
    }
    kept.sort();
    kept.dedup();
    if kept.is_empty() {
        return Err(AppError::new("identity.narrowed_to_nothing").on_field("modules"));
    }
    Ok(kept)
}

/// Write the chain entry for each delegation an owner's lost authority ends.
/// The identity layer has already cleared the field; this says who ended it.
pub(super) async fn note_delegations_ended(
    ctx: &Ctx,
    ending: Vec<(String, identity::Delegation)>,
) -> Result<()> {
    for (manager, dropped) in ending {
        identity::note_delegation_lapsed(
            ctx.handle(),
            ctx.principal(),
            ctx.tenant().as_str(),
            &manager,
            &dropped,
            None,
        )
        .await?;
    }
    Ok(())
}

/// Invitations a workspace may mail in an hour. A person inviting their
/// colleagues sends a handful; more than this is somebody using the
/// operator's mail server to write to strangers.
const INVITATIONS_AN_HOUR: i64 = 20;

/// Whether an invitation may go out by mail: never from a sandbox — anybody
/// at the demo's front door is an owner there — and not past the hourly
/// allowance. The person is invited either way; only the mail is held back.
pub async fn may_mail_an_invitation(ctx: &Ctx) -> Result<bool> {
    if crate::tenant::is_sandbox(ctx).await? {
        tracing::info!("an invitation in a sandbox was not mailed");
        return Ok(false);
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE count() FROM audit
             WHERE action = 'identity.invite' AND at > time::now() - 1h GROUP ALL",
        )
        .await
        .map_err(AppError::from)?;
    let sent: Vec<i64> = response.take(0).map_err(AppError::from)?;
    let sent = sent.first().copied().unwrap_or(0);
    if sent >= INVITATIONS_AN_HOUR {
        tracing::warn!(
            sent,
            "invitations over the hourly allowance were not mailed"
        );
        return Ok(false);
    }
    Ok(true)
}

async fn invitation_answer(ctx: &Ctx, user: &identity::User) -> Result<serde_json::Value> {
    let mut answer = out(user)?;
    // The registry redacts these fields. A repeated write answers only the id.
    answer["oneTimeCode"] = identity::invitation_code(ctx.handle(), user, ctx.principal())
        .await?
        .into();
    answer["minutes"] = identity::CODE_MINUTES.into();
    answer["secretLink"] = "/#sign-in-with-code".into();
    Ok(answer)
}

/// How somebody gets in next, whoever reads the page.
struct NextWayIn {
    /// Nothing opens the account, and no mail can carry a code: it has to be
    /// shown to somebody who may let them in.
    shown: bool,
    /// Nothing opens it, and a code comes by mail when they ask.
    mailed: bool,
    /// The only way back is a code that nobody here will be able to show them:
    /// said while they are still in, and once they are out.
    server: bool,
    /// They are out, a code lets them in, and a code from their authenticator
    /// app is asked for after it.
    app: bool,
}

async fn next_way_in(ctx: &Ctx, user: &identity::User) -> Result<NextWayIn> {
    let ways = identity::ways_in(ctx.handle(), &user.id).await?;
    let bare = user.state()?.may_sign_in() && !ways.keeps;
    let mails = bare && crate::mail_server::through(ctx.handle()).await?.is_some();
    // An owner is let in by another owner. One who is in now helps somebody
    // who is out; for somebody still in, only one who will be able to come
    // back counts.
    let server = if bare && !mails && user.role()? == Role::Owner {
        let others = identity::other_owners(ctx.handle(), &user.id).await?;
        !(others.comes_back || (others.now && !ways.signed_in))
    } else {
        false
    };
    Ok(NextWayIn {
        shown: bare && !mails && !ways.signed_in,
        mailed: mails && !ways.signed_in,
        server,
        app: bare
            && !ways.signed_in
            && second_step::has_app(ctx.handle(), &user.id).await?
            && second_step::is_asked_of(ctx.handle(), &user.id).await?,
    })
}

pub(super) fn seats_and_invitations() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "identity.seats",
            permission: "identity.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "How many people may sign in, and how many the plan allows",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&crate::plan::seats(&ctx).await?) }),
        },
        ActionDef {
            name: "identity.list",
            permission: "identity.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Everyone who may sign in to this workspace",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let listed = identity::list_users_page(ctx.handle(), &page).await?;
                    let mut value = serde_json::to_value(&listed)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    if let Some(rows) = value.get_mut("rows").and_then(|rows| rows.as_array_mut()) {
                        for row in rows {
                            note_delegation(row, ctx.timezone(), ctx.now());
                        }
                    }
                    Ok(value)
                })
            },
        },
        ActionDef {
            name: "identity.renew_invitation",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Replace an unaccepted invitation code when mail is unavailable",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    let user = identity::get_by_id(ctx.handle(), &args.id).await?;
                    guard_way_in(&ctx, &user)?;
                    if !ctx.principal().is_person() || !next_way_in(&ctx, &user).await?.shown {
                        return Err(AppError::forbidden("identity.invitation_unavailable"));
                    }
                    invitation_answer(&ctx, &user).await
                })
            },
        },
        ActionDef {
            name: "identity.invite",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Invite someone to this workspace",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Invite = read(input)?;
                    let role = args.role.unwrap_or(Role::Staff);
                    // Inviting somebody as an owner is making an owner. Without
                    // this a manager could invite an address they read and
                    // sign in with the code as the owner they had just made.
                    if role == Role::Owner && ctx.role() != Role::Owner {
                        return Err(AppError::forbidden("action.not_allowed")
                            .with("because", "only an owner may make somebody an owner"));
                    }
                    // An address already here is returned as it is, so it takes
                    // no seat. A new person does, and a full plan refuses them.
                    if crate::plan::adds_a_seat(crate::plan::state_of(&ctx, &args.email).await?) {
                        crate::plan::ensure_seat(&ctx).await?;
                    }
                    let (user, created) = identity::create_or_find(
                        ctx.handle(),
                        NewUser {
                            name: args.name.unwrap_or_else(|| args.email.clone()),
                            email: args.email,
                            role,
                            // An invitation carries no password. The person
                            // proves the address by using the code, and picks
                            // their own password afterwards or never.
                            password: None,
                        },
                    )
                    .await?;
                    // Told by e-mail, when this server sends mail: where to go
                    // and how to get in. No code in it — a code lasts minutes,
                    // and an invitation is read tomorrow.
                    let through = crate::mail_server::through(ctx.handle()).await?;
                    if created && ctx.principal().is_person() && through.is_none() {
                        return invitation_answer(&ctx, &user).await;
                    }
                    if let Some(through) = through
                        && may_mail_an_invitation(&ctx).await?
                    {
                        let address = crate::mail::address_of(ctx.tenant());
                        let workspace = ctx.tenant().as_str().to_string();
                        let mut params = vec![("workspace", workspace.as_str())];
                        if let Some(address) = address.as_deref() {
                            params.push(("address", address));
                        }
                        let body_code = if address.is_some() {
                            "mail.invite.body"
                        } else {
                            "mail.invite.body_no_address"
                        };
                        crate::mail_server::send_later(
                            through,
                            user.email.clone(),
                            crate::i18n::in_every_language("mail.invite.subject", &params)
                                .replace("\n\n---\n\n", " / "),
                            crate::i18n::in_every_language(body_code, &params),
                        );
                    }
                    let mut answer = out(&user)?;
                    answer["next"] = serde_json::json!({"screen": "screen:identity.people"});
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "identity.add_company",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a company to this workspace",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: NewCompany = read(input)?;
                    let session = ctx.principal().session.clone();
                    let user = ctx.principal().user.clone();
                    let seen = ctx.companies();
                    let current = ctx.current_company();
                    out(&identity::add_company(
                        ctx.handle(),
                        session.as_deref(),
                        &user,
                        &seen,
                        current.as_deref(),
                        &args.id,
                        &args.name,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "identity.set_role",
            permission: "identity.write",
            kind: ActionKind::Write,
            // Changing what someone may do ends every session they hold, so a
            // person is asked first and an agent has to surface the question.
            confirm: true,
            script_safe: false,
            summary: "Change what someone may do here",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: SetRole = read(input)?;
                    let before = identity::get_user(ctx.handle(), &args.email).await?;
                    guard_authority(&ctx, &before, Some(args.role))?;
                    ctx.remember(&before);
                    let asked = serde_json::json!({ "email": args.email, "role": args.role });
                    if let Some(waiting) =
                        asked_first(&ctx, ROLE_CHANGE, &before, "identity.set_role", asked).await?
                    {
                        return Ok(waiting);
                    }
                    let lapse = identity::delegation_to_lapse(&before, args.role);
                    // An owner who stops being one ends the delegations that
                    // named them as well as their own, if they held one.
                    let ending = if before.role()? == Role::Owner && args.role != Role::Owner {
                        identity::delegations_held_for(ctx.handle(), &before.id).await?
                    } else {
                        Vec::new()
                    };
                    let user =
                        identity::set_role_by(ctx.handle(), &args.email, args.role, ctx.actor())
                            .await?;
                    if let Some(dropped) = lapse {
                        identity::note_delegation_lapsed(
                            ctx.handle(),
                            ctx.principal(),
                            ctx.tenant().as_str(),
                            &before.id,
                            &dropped,
                            None,
                        )
                        .await?;
                    }
                    note_delegations_ended(&ctx, ending).await?;
                    out(&user)
                })
            },
        },
    ]
}

pub(super) fn set_password() -> Vec<ActionDef> {
    vec![ActionDef {
        name: "identity.set_password",
        permission: "identity.write",
        kind: ActionKind::Write,
        confirm: true,
        script_safe: false,
        summary: "Give somebody a password, ending every session they hold",
        personal: PERSON,
        handler: |ctx, input| {
            Box::pin(async move {
                let args: Password = read(input)?;
                guard_password(ctx.handle(), &args.password).await?;
                let target = identity::get_user(ctx.handle(), &args.email).await?;
                // Setting somebody's password is signing in as them. A
                // manager who could do it to an owner could become one.
                guard_way_in(&ctx, &target)?;
                // A closed account is opened by a password, which is a
                // seat the same as inviting them again.
                if crate::plan::adds_a_seat(Some(target.state()?)) {
                    crate::plan::ensure_seat(&ctx).await?;
                }
                let me = ctx.principal();
                let user = if me.user == target.id {
                    identity::choose_password(ctx.handle(), me, &args.password).await?
                } else {
                    identity::give_password(ctx.handle(), &target, &args.password, me).await?
                };
                out(&user)
            })
        },
    }]
}

/// Both the account button and a link to it must respect the target's role.
/// One's own is closed under My account. Only an owner closes an owner's, so
/// with that the last one is never offered.
pub async fn may_disable(ctx: &Ctx, user: &identity::User) -> Result<bool> {
    Ok(!ctx.principal().view_only
        && ctx.actor() != user.id
        && crate::permission::allows_for(ctx.principal(), "identity.read")
        && crate::permission::allows_for(ctx.principal(), "identity.write")
        && guard_authority(ctx, user, None).is_ok()
        && user.state()?.may_sign_in()
        && identity::shares_company(ctx.handle(), &user.id).await?)
}

pub(super) fn person_and_second_step() -> Vec<ActionDef> {
    vec![
        ActionDef {
            // One person, as an owner or a manager reads them: who they are
            // and whether they sign in with an app (spec 035). What an owner
            // may grant them is decided here for the screen (spec 149).
            name: "identity.person",
            permission: "identity.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One person who may sign in here, and whether they use a code from an app",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    let person = identity::get_by_id(ctx.handle(), &args.id).await?;
                    let second = second_step::has_app(ctx.handle(), &person.id).await?;
                    let last = identity::is_the_last_owner(ctx.handle(), &person).await?;
                    let mut shown = person_for_the_screen(&ctx, &person, second, last)?;
                    // The role choices already require identity.write and authority over this person.
                    let lets_in = shown["roles"].is_array() && guard_way_in(&ctx, &person).is_ok();
                    let next = next_way_in(&ctx, &person).await?;
                    let renews = lets_in && ctx.principal().is_person() && next.shown;
                    shown["mayRenewInvitation"] = renews.into();
                    // What is left to do for somebody nothing opens the door
                    // to: a changed role ends a code, and so do ten minutes.
                    shown["needsFreshCode"] = (renews
                        && !identity::has_living_invitation_code(ctx.handle(), &person).await?)
                        .into();
                    shown["asksForACode"] = next.mailed.into();
                    // No other owner can let this one in: the server can.
                    shown["needsTheServer"] = next.server.into();
                    // A fresh code alone does not open an account whose app is
                    // asked for after it: an owner takes the app away, or the
                    // server where no owner is left to.
                    shown["asksForTheApp"] = (next.app && !next.server).into();
                    shown["appNeedsTheServer"] = (next.app && next.server).into();
                    if may_disable(&ctx, &person).await? {
                        shown["mayDisable"] = serde_json::Value::Bool(true);
                    }
                    Ok(shown)
                })
            },
        },
        ActionDef {
            // A lost phone (spec 035): the owner's alone, never their own.
            name: "identity.second_step_reset",
            permission: "identity.admin",
            kind: ActionKind::Write,
            // Their sessions end, and the person is mailed: asked first.
            confirm: true,
            script_safe: false,
            summary: "Remove somebody's authenticator app, for a lost phone: their sessions end and they are told by mail",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    // The same spare as disable and set_role (spec 149). This
                    // handler does not otherwise ask `guard_authority`.
                    let person = identity::get_by_id(ctx.handle(), &args.id).await?;
                    guard_authority(&ctx, &person, None)?;
                    let (person, had) =
                        second_step::reset_for(ctx.handle(), &ctx.principal().user, &args.id)
                            .await?;
                    let through = if crate::tenant::is_sandbox(&ctx).await? {
                        None
                    } else {
                        crate::mail_server::through(ctx.handle()).await?
                    };
                    match through {
                        Some(through) => {
                            let (subject, body) =
                                second_step::reset_mail(ctx.tenant().as_str(), ctx.now());
                            crate::mail_server::send_later(
                                through,
                                person.email.clone(),
                                subject,
                                body,
                            );
                        }
                        None => {
                            tracing::info!("a reset second step was not mailed: no mail here");
                        }
                    }
                    out(&serde_json::json!({ "id": person.id, "hadOne": had }))
                })
            },
        },
        ActionDef {
            name: "identity.second_step_requirement",
            permission: "identity.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether everybody here must sign in with a code from an app",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { requirement_shown(&ctx).await }),
        },
        ActionDef {
            name: "identity.require_second_step",
            permission: "identity.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Require a code from an app of everybody here when they sign in, or stop requiring it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Requiring = read(input)?;
                    let before = second_step::requirement(ctx.handle()).await?;
                    ctx.remember(&before);
                    second_step::require(
                        ctx.handle(),
                        &ctx.principal().user,
                        ctx.actor(),
                        args.required.unwrap_or(before.required),
                        args.version,
                        ctx.now(),
                    )
                    .await?;
                    requirement_shown(&ctx).await
                })
            },
        },
    ]
}

pub(super) fn modules_and_accounts() -> Vec<ActionDef> {
    vec![
        ActionDef {
            // Spec 037: the modules one person may open, or every one again
            // with none. The leaders narrow the people below them.
            name: "identity.set_modules",
            permission: "identity.write",
            kind: ActionKind::Write,
            // A narrowing holds from the person's next call, in every session
            // they have open: asked first.
            confirm: true,
            script_safe: false,
            summary: "Let one person open only the chosen modules, or every module again",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Narrowing = read(input)?;
                    let before = narrowable(&ctx, &args.email).await?;
                    ctx.remember(&before);
                    let modules = match args.modules {
                        Some(modules) => Some(of_the_workspace(&ctx, modules)?),
                        None => None,
                    };
                    let asked = serde_json::json!({ "email": args.email, "modules": modules });
                    if let Some(waiting) =
                        asked_first(&ctx, MODULE_ACCESS, &before, "identity.set_modules", asked)
                            .await?
                    {
                        return Ok(waiting);
                    }
                    let user = identity::set_modules(ctx.handle(), &args.email, modules).await?;
                    out(&user)
                })
            },
        },
        ActionDef {
            // The explainer's screen (spec 037): one module closed to one
            // person, the list worked out from what they reach now.
            name: "identity.close_module",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close one module to one person",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    one_module(&ctx, &args.id, false).await
                })
            },
        },
        ActionDef {
            name: "identity.open_module",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Open one module to one person again",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = read(input)?;
                    one_module(&ctx, &args.id, true).await
                })
            },
        },
        ActionDef {
            name: "identity.disable",
            permission: "identity.write",
            kind: ActionKind::Write,
            // Somebody who leaves has to stop being able to come in, today and
            // not at the end of their thirty-day session.
            confirm: true,
            script_safe: false,
            summary: "Close somebody's account and end every session they hold",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Who = read(input)?;
                    let before = identity::get_user(ctx.handle(), &args.email).await?;
                    guard_authority(&ctx, &before, None)?;
                    ctx.remember(&before);
                    let asked = serde_json::json!({ "email": args.email });
                    if let Some(waiting) =
                        asked_first(&ctx, ACCOUNT_CLOSED, &before, "identity.disable", asked)
                            .await?
                    {
                        return Ok(waiting);
                    }
                    let ending = if before.role()? == Role::Owner {
                        identity::delegations_held_for(ctx.handle(), &before.id).await?
                    } else {
                        Vec::new()
                    };
                    let user = identity::set_state_by(
                        ctx.handle(),
                        &args.email,
                        identity::UserState::Disabled,
                        ctx.actor(),
                    )
                    .await?;
                    note_delegations_ended(&ctx, ending).await?;
                    out(&user)
                })
            },
        },
        ActionDef {
            name: "identity.enable",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Reopen a closed account",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Who = read(input)?;
                    let before = identity::get_user(ctx.handle(), &args.email).await?;
                    guard_authority(&ctx, &before, None)?;
                    ctx.remember(&before);
                    if crate::plan::adds_a_seat(Some(before.state()?)) {
                        crate::plan::ensure_seat(&ctx).await?;
                    }
                    let user =
                        identity::set_state(ctx.handle(), &args.email, identity::UserState::Active)
                            .await?;
                    out(&user)
                })
            },
        },
        ActionDef {
            name: "identity.revoke",
            permission: "identity.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "End every session one person holds",
            personal: PERSON,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Who = read(input)?;
                    let user = identity::get_user(ctx.handle(), &args.email).await?;
                    guard_authority(&ctx, &user, None)?;
                    ctx.remember(&user);
                    identity::revoke_all(ctx.handle(), &user.id).await?;
                    out(&serde_json::json!({ "email": user.email, "revoked": true }))
                })
            },
        },
        ActionDef {
            name: "identity.give",
            permission: "identity.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Add one permission to an account",
            personal: PERSON,
            handler: |ctx, input| Box::pin(give(ctx, input)),
        },
        ActionDef {
            name: "identity.take",
            permission: "identity.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take one permission off an account",
            personal: PERSON,
            handler: |ctx, input| Box::pin(take(ctx, input)),
        },
        ActionDef {
            name: "identity.delegate",
            permission: "identity.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Give a manager a delegation, or replace the one they hold",
            personal: PERSON,
            handler: |ctx, input| Box::pin(delegate(ctx, input)),
        },
        ActionDef {
            name: "identity.recall",
            permission: "identity.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a delegation back",
            personal: PERSON,
            handler: |ctx, input| Box::pin(recall(ctx, input)),
        },
    ]
}
