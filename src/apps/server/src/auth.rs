//! The things a caller may do before anyone knows who they are.
//!
//! They travel through the same endpoint as every other action, because a
//! client that has one way to ask for things is a client with no route table.
//! What makes them different is written down in one place, `PUBLIC`, and a test
//! asserts that the list does not grow by accident. The previous system had 305
//! protected endpoints with no check on them at all, which is what happens when
//! "open to everyone" is a property of each handler rather than one list.

use serde::Deserialize;
use xlarge_platform::audit;
use xlarge_platform::context;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::door;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, Code, Credential, Grant, Opened, Principal};
use xlarge_platform::passkey::{self, CanonicalOrigin};
use xlarge_platform::sso;

/// Everything a caller may do without a session. Short, and checked by a test.
pub const PUBLIC: [&str; 14] = [
    "auth.sign_in",
    "auth.request_code",
    "auth.sign_in_with_code",
    "auth.passkey_start",
    "auth.passkey_finish",
    "auth.sign_out",
    // A forgotten password (spec 178). Asking is answered the same way whether
    // or not the address has an account; the token sets a new password once.
    "auth.request_password_reset",
    "auth.reset_password",
    // Single sign-on (spec 074): leaving for the workspace's provider, and
    // coming back from it with a code.
    "auth.single_sign_on_start",
    "auth.single_sign_on",
    // A customer following the link the laboratory sent them. It opens a
    // portal session, which the registry lets read that customer's rows and
    // nothing else.
    "customer_portal.open",
    // A subcontractor following the link the workshop gave them. Its session
    // reads that subcontractor's orders and nothing else (spec 178, C27).
    "subcontracting.portal_open",
    // An applicant opening the survey the recruitment team sent them, and
    // answering it; the score is kept on the applicant (spec 178, C46/B38).
    "recruitment.survey_open",
    "recruitment.survey_answer",
];

pub fn is_public(action: &str) -> bool {
    PUBLIC.contains(&action)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasswordInput {
    email: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmailInput {
    email: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeInput {
    email: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasskeyFinishInput {
    ceremony: String,
    response: serde_json::Value,
}

/// The code from the mail, and the password it sets.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetInput {
    token: String,
    password: String,
}

/// What a tab brought back from a single sign-on provider: the provider's
/// `state` and code, and the flow the tab kept since it left. Nothing else is
/// read: where to come back to is the workspace's own address, never a
/// request's.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderReturn {
    #[serde(default)]
    flow: String,
    state: String,
    code: String,
}

/// Run one public action. `token` is whatever the request carried, which only
/// signing out has any use for; `client` is who is knocking, as far as the
/// server can tell (`http::client_of`).
pub async fn call(
    db: &Db,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
    token: Option<&str>,
    client: &str,
) -> Result<serde_json::Value> {
    call_at_origin(db, tenant, action, input, token, client, None).await
}

fn canonical_origin(
    handle: &Handle,
    supplied: Option<&CanonicalOrigin>,
) -> Result<CanonicalOrigin> {
    match supplied {
        Some(origin) => Ok(origin.clone()),
        None => CanonicalOrigin::for_tenant(handle),
    }
}

async fn call_at_origin(
    db: &Db,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
    token: Option<&str>,
    client: &str,
    origin: Option<&CanonicalOrigin>,
) -> Result<serde_json::Value> {
    let handle = context::door(db, tenant).await?;
    let now = db.clock().now();
    // A caller turned away too often this quarter of an hour is answered
    // before anything is read, checked or written (`door.rs`). A way in that
    // checks something worth guessing at counts the attempt before it checks
    // it, and takes a right one back (spec 080): read first and counted after,
    // a burst of two hundred from one caller was never turned away. Signing
    // out is not a way in, and a person leaving is never kept waiting; a
    // single sign-on start checks nothing and writes nothing, so a company
    // signing in from one address at nine in the morning is not counted.
    let counted = !matches!(action, "auth.sign_out" | "auth.single_sign_on_start");
    let shut = if counted {
        door::attempt(&handle, client, now).await?
    } else {
        action != "auth.sign_out" && door::is_shut(&handle, client, now).await?
    };
    if shut {
        return Err(
            AppError::too_many("auth.too_many_attempts").with("minutes", door::WINDOW_MINUTES)
        );
    }
    let turned_away = || count_refusal(&handle, client, now);
    let came_in = || take_back(&handle, client, now);
    match action {
        "customer_portal.open" => {
            // Only for a workspace that has the portal: a link issued before
            // the module was withdrawn opens nothing.
            if !xlarge_platform::entitlement::live(db, tenant)
                .await?
                .contains("customer_portal")
            {
                return Err(AppError::forbidden("entitlement.not_enabled")
                    .with("module", "customer_portal"));
            }
            let args: xlarge_module_customer_portal::model::Opening = read(input)?;
            let opened = xlarge_module_customer_portal::actions::open(&handle, args).await;
            match &opened {
                // Which link and whose: ids, never the secret.
                Ok(it) => {
                    came_in().await;
                    note(
                        &handle,
                        tenant,
                        "customer_portal.opened",
                        &Principal::system(),
                        serde_json::json!({ "link": it.link, "partner": it.partner }),
                    )
                    .await;
                }
                Err(_) => {
                    note(
                        &handle,
                        tenant,
                        "customer_portal.refused",
                        &Principal::system(),
                        serde_json::json!({}),
                    )
                    .await;
                }
            }
            opened.map(|it| it.session)
        }
        "subcontracting.portal_open" => {
            // Only for a workspace that has subcontracting: a link issued
            // before the module was withdrawn opens nothing.
            if !xlarge_platform::entitlement::live(db, tenant)
                .await?
                .contains("subcontracting")
            {
                return Err(
                    AppError::forbidden("entitlement.not_enabled").with("module", "subcontracting")
                );
            }
            let args: xlarge_module_subcontracting::model::Opening = read(input)?;
            let opened = xlarge_module_subcontracting::portal::open(&handle, args).await;
            match &opened {
                Ok(it) => {
                    came_in().await;
                    note(
                        &handle,
                        tenant,
                        "subcontracting.portal_opened",
                        &Principal::system(),
                        serde_json::json!({ "link": it.link, "subcontractor": it.subcontractor }),
                    )
                    .await;
                }
                Err(_) => {
                    note(
                        &handle,
                        tenant,
                        "subcontracting.portal_refused",
                        &Principal::system(),
                        serde_json::json!({}),
                    )
                    .await;
                }
            }
            opened.map(|it| it.session)
        }
        "recruitment.survey_open" | "recruitment.survey_answer" => {
            if !xlarge_platform::entitlement::live(db, tenant)
                .await?
                .contains("recruitment")
            {
                return Err(
                    AppError::forbidden("entitlement.not_enabled").with("module", "recruitment")
                );
            }
            let args: xlarge_module_recruitment::model::SurveyAnswer = read(input)?;
            if action == "recruitment.survey_open" {
                let shown = xlarge_module_recruitment::survey::open(&handle, &args.token).await?;
                serde_json::to_value(shown).map_err(|_| AppError::internal("action.bad_output"))
            } else {
                let answer = xlarge_module_recruitment::survey::answer(&handle, args).await?;
                serde_json::to_value(answer).map_err(|_| AppError::internal("action.bad_output"))
            }
        }
        "auth.sign_in" => {
            let args: PasswordInput = read(input)?;
            // A directory, when the owner connected one (spec 178, B53). A
            // person it does not know falls through to the password. A
            // directory that cannot be asked is a clear error.
            if let Some(opened) =
                xlarge_platform::ldap::try_sign_in(&handle, &args.email, &args.password).await?
            {
                return match opened {
                    Opened::Session(grant) => {
                        came_in().await;
                        note_signed_in(&handle, tenant, &grant, "ldap").await;
                        out(&grant)
                    }
                    Opened::Waiting(held) => {
                        came_in().await;
                        out(&held)
                    }
                };
            }
            let offered = Credential::Password(&args.password);
            let (opened, locked) = identity::sign_in_as_asked(&handle, &args.email, offered).await;
            match opened {
                Ok(Opened::Session(grant)) => {
                    came_in().await;
                    note_signed_in(&handle, tenant, &grant, "password").await;
                    out(&grant)
                }
                // A person with an app, or in a workspace that requires one,
                // waits for its code (spec 035); the door writes the sign-in
                // to the chain when the code opens the session.
                Ok(Opened::Waiting(held)) => {
                    came_in().await;
                    out(&held)
                }
                Err(refused) => {
                    note_refused(&handle, tenant, &args.email, "password", locked).await;
                    Err(refused)
                }
            }
        }
        "auth.request_code" => {
            // Answered no sooner than this, whoever asks: a known address does
            // a code row and a chain entry that an unknown one does not, and a
            // stranger timing the answer would otherwise learn who has an
            // account (the phase-3 audit). The mail itself goes in the
            // background already.
            let floor = tokio::time::Instant::now() + CODE_ANSWER_FLOOR;
            // Counted at the door above whether or not the address is
            // somebody's, and never taken back: every request that names one
            // either writes to the chain or says nothing about an address a
            // stranger is probing, and both are what the door limits.
            let args: EmailInput = read(input)?;
            let code = identity::request_code(&handle, &args.email).await?;
            match code {
                Some(code) => {
                    // A way in, handed out. The chain says to which account
                    // and when, by its id and never its address (spec 014),
                    // never the code itself, and names the machine rather than
                    // a person: nobody proved who asked. This is the entry
                    // `xlarge-server admin user code` already writes for the same act.
                    note(
                        &handle,
                        tenant,
                        "auth.code_issued",
                        &Principal::system(),
                        serde_json::json!({ "account": code.user }),
                    )
                    .await;
                    deliver(&handle, &code).await;
                }
                // An address nobody has is answered exactly like one that
                // exists. The caller cannot tell, and neither can a stranger —
                // and nothing is written to the chain either, because an entry
                // saying "nobody has this address" is that same sentence said
                // in a place that is append-only and travels in a takeout.
                None => tracing::info!("a sign-in code was asked for an unknown address"),
            }
            tokio::time::sleep_until(floor).await;
            Ok(serde_json::json!({ "sent": true }))
        }
        "auth.request_password_reset" => {
            // The same floor as a sign-in code: a known address writes a token
            // that an unknown one does not, and a stranger timing the answer
            // would otherwise learn who has an account.
            let floor = tokio::time::Instant::now() + CODE_ANSWER_FLOOR;
            let args: EmailInput = read(input)?;
            let through = xlarge_platform::mail_server::through(&handle)
                .await
                .unwrap_or_else(|err| {
                    tracing::error!(
                        code = err.code,
                        "the workspace's mail server could not be read"
                    );
                    None
                });
            // Without delivery, leave earlier links usable and never look up
            // the address. The response floor applies in either case.
            let Some(through) = through else {
                tokio::time::sleep_until(floor).await;
                return Ok(
                    serde_json::json!({"sent": false, "said": {"code": "auth.reset_no_mail"}}),
                );
            };
            let asked = xlarge_platform::reset::ask(&handle, &args.email, client, now).await?;
            match &asked.mail {
                Some(mail) => {
                    // Which account, by its id and never its address, and never
                    // the token. Nobody proved who asked.
                    note(
                        &handle,
                        tenant,
                        "auth.reset_asked",
                        &Principal::system(),
                        serde_json::json!({ "account": mail.user }),
                    )
                    .await;
                    deliver_reset(through, mail);
                }
                // An address nobody has, or one that cannot sign in, is
                // answered exactly like one that was sent a message. Nothing
                // is written to the chain: an entry saying so would be that
                // sentence in a place that is append-only.
                None => tracing::info!(
                    "a password reset was asked for an address that was not sent one"
                ),
            }
            tokio::time::sleep_until(floor).await;
            Ok(asked.answer)
        }
        "auth.reset_password" => {
            let args: ResetInput = read(input)?;
            let done = xlarge_platform::reset::reset(&handle, &args.token, &args.password).await?;
            note(
                &handle,
                tenant,
                "auth.password_reset",
                &Principal::system(),
                serde_json::json!({ "account": done.user }),
            )
            .await;
            Ok(done.answer)
        }
        "auth.sign_in_with_code" => {
            let args: CodeInput = read(input)?;
            let offered = Credential::Code(&args.code);
            let (opened, locked) = identity::sign_in_as_asked(&handle, &args.email, offered).await;
            match opened {
                Ok(Opened::Session(grant)) => {
                    came_in().await;
                    note_signed_in(&handle, tenant, &grant, "code").await;
                    out(&grant)
                }
                // A person with an app, or in a workspace that requires one,
                // waits for its code (spec 035); the door writes the sign-in
                // to the chain when the code opens the session.
                Ok(Opened::Waiting(held)) => {
                    came_in().await;
                    out(&held)
                }
                Err(refused) => {
                    note_refused(&handle, tenant, &args.email, "code", locked).await;
                    Err(refused)
                }
            }
        }
        "auth.passkey_start" => {
            let started = match canonical_origin(&handle, origin) {
                Ok(origin) => passkey::start_authentication(&handle, &origin).await,
                Err(refused) => Err(refused),
            };
            match started {
                Ok(started) => {
                    // A start needs no secret and writes a ceremony. Unlike a
                    // successful password or assertion, it must stay counted.
                    out(&started)
                }
                Err(refused) => {
                    note(
                        &handle,
                        tenant,
                        "auth.sign_in_refused",
                        &Principal::system(),
                        serde_json::json!({ "with": "passkey", "check": refused.code.clone() }),
                    )
                    .await;
                    Err(refused)
                }
            }
        }
        "auth.passkey_finish" => {
            let args: PasskeyFinishInput = read(input)?;
            let response = read(args.response)?;
            let opened = match canonical_origin(&handle, origin) {
                Ok(origin) => {
                    passkey::finish_authentication(&handle, &args.ceremony, &response, &origin)
                        .await
                }
                Err(refused) => Err(refused),
            };
            match opened {
                Ok(Opened::Session(grant)) => {
                    came_in().await;
                    note_signed_in(&handle, tenant, &grant, "passkey").await;
                    out(&grant)
                }
                Ok(Opened::Waiting(held)) => {
                    came_in().await;
                    out(&held)
                }
                Err(refused) => {
                    note(
                        &handle,
                        tenant,
                        "auth.sign_in_refused",
                        &Principal::system(),
                        serde_json::json!({ "with": "passkey", "check": refused.code.clone() }),
                    )
                    .await;
                    Err(refused)
                }
            }
        }
        "auth.single_sign_on_start" => {
            // A start writes nothing — the tab keeps the flow — so it is not
            // counted: a company signing in from one address at nine in the
            // morning does not shut its own door. One refused is.
            let tenant = xlarge_platform::db::TenantId::parse(tenant)?;
            let started = match sso::start(&handle, &tenant, now).await {
                Ok(started) => started,
                Err(refused) => {
                    turned_away().await;
                    return Err(refused.into());
                }
            };
            // The client's word for "the browser goes to this address": the
            // provider's, with the request in it (spec 036's shape), and the
            // flow this tab keeps until it comes back.
            Ok(serde_json::json!({
                "away": true,
                "secretLink": started.url,
                "signInFlow": started.flow,
            }))
        }
        "auth.single_sign_on" => {
            let args: ProviderReturn = read(input)?;
            let tenant_id = xlarge_platform::db::TenantId::parse(tenant)?;
            let back = sso::Back {
                flow: &args.flow,
                state: &args.state,
                code: &args.code,
            };
            match sso::sign_in(&handle, &tenant_id, back, now).await {
                Ok(Opened::Session(grant)) => {
                    came_in().await;
                    note_signed_in(&handle, tenant, &grant, "single_sign_on").await;
                    out(&grant)
                }
                // Asked for the second step: the door writes the sign-in to
                // the chain when the app's code opens the session.
                Ok(Opened::Waiting(held)) => {
                    came_in().await;
                    out(&held)
                }
                Err(refused) => {
                    // Which check refused, for whoever reads the chain; the
                    // person is told the same thing whichever it was.
                    note(
                        &handle,
                        tenant,
                        "auth.sign_in_refused",
                        &Principal::system(),
                        serde_json::json!({ "with": "single_sign_on", "check": refused.check() }),
                    )
                    .await;
                    Err(refused.into())
                }
            }
        }
        "auth.sign_out" => {
            if let Some(token) = token {
                // Who is leaving, read before the session that says so is
                // ended. A token nobody recognises ends nothing and leaves
                // nothing, and the answer is the same either way.
                let principal = identity::authenticate(&handle, token).await.ok();
                identity::revoke_token(&handle, token).await?;
                if let Some(principal) = principal {
                    if principal.kind == "person" {
                        xlarge_platform::presence::leave(tenant, &principal.user);
                    }
                    note(
                        &handle,
                        tenant,
                        "auth.signed_out",
                        &principal,
                        // The actor is who left; nothing else to say.
                        serde_json::json!({}),
                    )
                    .await;
                }
            }
            Ok(serde_json::json!({ "signedOut": true }))
        }
        other => Err(AppError::not_found("action.unknown").with("action", other)),
    }
}

/// A right attempt taken back from this caller's count (spec 080). One that
/// cannot be written is said loudly and changes nothing about the answer.
async fn take_back(handle: &Handle, client: &str, now: chrono::DateTime<chrono::Utc>) {
    if let Err(err) = door::came_in(handle, client, now).await {
        tracing::error!(error = %err, "a right attempt at the door was not taken back");
    }
}

/// One more refusal for this caller. A count that cannot be written is said
/// loudly and changes nothing about the answer: the person at the door is
/// owed the same refusal either way.
async fn count_refusal(handle: &Handle, client: &str, now: chrono::DateTime<chrono::Utc>) {
    if let Err(err) = door::turned_away(handle, client, now).await {
        tracing::error!(error = %err, "a refusal at the door was not counted");
    }
}

/// How long asking for a code takes at the least, so the answer for an
/// address with an account and one without cannot be told apart by the clock.
pub const CODE_ANSWER_FLOOR: std::time::Duration = std::time::Duration::from_millis(300);

/// Whole minutes a code has left, counted up: a code made a moment ago lasts
/// ten minutes, and saying nine — whole minutes counted down — told a person
/// it lasted less than it does (the phase-3 audit).
fn minutes_left(
    expires_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> i64 {
    let seconds = (expires_at - now).num_seconds().max(1);
    (seconds + 59) / 60
}

/// Where a sign-in code goes: to the person's own address when the workspace's
/// mail goes through a mail server — the operator's, or one its owner entered
/// (`xlarge_platform::mail_server`) — sent in the background so the answer
/// takes as long for an address that exists as for one that does not;
/// otherwise nowhere, as below.
pub(crate) async fn deliver(handle: &xlarge_platform::db::Handle, code: &Code) {
    let through = xlarge_platform::mail_server::through(handle)
        .await
        .unwrap_or_else(|err| {
            tracing::error!(
                code = err.code,
                "the workspace's mail server could not be read"
            );
            None
        });
    if let Some(through) = through {
        let minutes = minutes_left(code.expires_at, chrono::Utc::now()).to_string();
        let params = [("code", code.code.as_str()), ("minutes", minutes.as_str())];
        xlarge_platform::mail_server::send_later(
            through,
            code.email.clone(),
            xlarge_platform::i18n::in_every_language("mail.code.subject", &[])
                .replace("\n\n---\n\n", " / "),
            xlarge_platform::i18n::in_every_language("mail.code.body", &params),
        );
        return;
    }
    deliver_nowhere(code);
}

/// Queue the reset through the mail server checked before issuing the token.
fn deliver_reset(
    through: xlarge_platform::mail_server::Through,
    mail: &xlarge_platform::reset::ResetMail,
) {
    let minutes = mail.minutes.to_string();
    let params = [
        ("token", mail.token.as_str()),
        ("minutes", minutes.as_str()),
    ];
    xlarge_platform::mail_server::send_later(
        through,
        mail.email.clone(),
        xlarge_platform::i18n::in_every_language("mail.reset.subject", &[])
            .replace("\n\n---\n\n", " / "),
        xlarge_platform::i18n::in_every_language("mail.reset.body", &params),
    );
}

/// Where a sign-in code goes while there is no mailer.
///
/// Two gates, both deliberate. `debug_assertions` is off in a release build, so
/// the arm that can write a live code is not in the binary an operator runs at
/// all. `XLARGE_CODE_TO_LOG` is unset unless somebody at a terminal set it, so
/// even a development build does not mint a spendable credential into a log
/// merely by being run. Without them the code is made, kept as a digest, and
/// delivered nowhere; `xlarge-server admin user code` is how an operator hands one out,
/// and that path says so in the chain.
///
/// Delivery is still an adapter with no provider behind it: choosing one needs a
/// domain, a sending reputation and money, and none of those are decisions to
/// make while building the floor.
#[cfg(debug_assertions)]
fn deliver_nowhere(code: &Code) {
    /// The one thing a developer sets to have the code written out.
    const CODE_TO_LOG: &str = "XLARGE_CODE_TO_LOG";

    if std::env::var_os(CODE_TO_LOG).is_some() {
        tracing::warn!(
            email = code.email,
            code = code.code,
            "sign-in code (development delivery)"
        );
    } else {
        tracing::info!(
            variable = CODE_TO_LOG,
            "a sign-in code was made; this build writes one out only when that variable is set"
        );
    }
}

#[cfg(not(debug_assertions))]
fn deliver_nowhere(_code: &Code) {
    tracing::info!("a sign-in code was made and this build has nothing to deliver it with");
}

/// An entry in the chain for something that happened at the door.
///
/// Public actions never reach `Registry::call`, which is where every
/// other write records itself, so they record themselves — the same shape the
/// command line uses for an act that is not an action (`note_in_the_chain`).
/// A chain that cannot be written is not a reason to refuse somebody the door,
/// so it is said in the registry's own words and loudly.
async fn note(
    handle: &Handle,
    tenant: &str,
    action: &str,
    principal: &Principal,
    input: serde_json::Value,
) {
    let record = audit::Record {
        // Not about one record of a module's (spec 008).
        subject: None,
        tenant,
        action,
        principal,
        input: Some(input.clone()),
        before: None,
        after: None,
    };
    if let Err(err) = audit::write(handle, record).await {
        tracing::error!(
            action,
            tenant,
            actor = principal.user,
            error = %err,
            input = %input,
            "AUDIT NOT WRITTEN: a change was made and the chain does not say so"
        );
    }
}

async fn passkey_of_session(handle: &Handle, session: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(passkey) FROM ONLY type::record('session', $id)
             WHERE passkey IS NOT NONE",
        )
        .bind(("id", session.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// Somebody came in: the entry names them, by the session they were just given
/// rather than by a `Principal` put together here, because authenticating a
/// token is how one comes into existence everywhere else.
async fn note_signed_in(handle: &Handle, tenant: &str, grant: &Grant, with: &str) {
    match identity::authenticate(handle, &grant.token).await {
        Ok(principal) => {
            let passkey = if with == "passkey" {
                match principal.session.as_deref() {
                    Some(session) => match passkey_of_session(handle, session).await {
                        Ok(passkey) => passkey,
                        Err(err) => {
                            tracing::error!(error = %err, "a signed-in session's passkey id could not be read");
                            None
                        }
                    },
                    None => None,
                }
            } else {
                None
            };
            note(
                handle,
                tenant,
                "auth.signed_in",
                &principal,
                serde_json::json!({
                    "with": with,
                    "session": principal.session.clone(),
                    "passkey": passkey,
                }),
            )
            .await;
        }
        Err(err) => tracing::error!(
            tenant,
            error = %err,
            "AUDIT NOT WRITTEN: somebody signed in and the chain does not say so"
        ),
    }
}

/// Somebody was turned away, and the fifth of those in a row locks the account.
///
/// The actor is the machine: which person was at the keyboard is exactly what a
/// refused sign-in does not establish. What was typed stands in the entry as the
/// workspace's pseudonym of it (spec 014, the company's C2): the chain cannot
/// forget, and a stranger's typing is nobody's record to keep. The entry is the
/// same one whether or not anybody has that address, so the chain says no more
/// about it than the answer on the wire does.
///
/// A lockout gets an entry of its own beside the refusal, because it is a
/// second thing that happened: somebody is now shut out of their own workspace
/// for a quarter of an hour, and reading that out of five refusals in a row is
/// work the chain should not leave to whoever is looking.
async fn note_refused(handle: &Handle, tenant: &str, email: &str, with: &str, locked: bool) {
    let address = match identity::pseudonym(handle, email).await {
        Ok(address) => address,
        Err(err) => {
            tracing::error!(tenant, error = %err, "a refusal's pseudonym could not be made");
            String::new()
        }
    };
    note(
        handle,
        tenant,
        "auth.sign_in_refused",
        &Principal::system(),
        serde_json::json!({ "address": address, "with": with }),
    )
    .await;
    if locked {
        // Somebody's account, now shut: named by its id, which an address
        // that locked something always has.
        let account = identity::get_user(handle, email)
            .await
            .ok()
            .map(|user| user.id);
        note(
            handle,
            tenant,
            "auth.locked_out",
            &Principal::system(),
            serde_json::json!({ "account": account, "minutes": identity::LOCKOUT_MINUTES }),
        )
        .await;
    }
}

fn read<T: serde::de::DeserializeOwned>(input: serde_json::Value) -> Result<T> {
    serde_json::from_value(input).map_err(|err| {
        tracing::debug!(error = %err, "an auth call was not shaped as expected");
        AppError::new("action.bad_input")
    })
}

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|err| {
        tracing::error!(error = %err, "an auth result could not be serialised");
        AppError::internal("action.bad_output")
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_code_made_a_moment_ago_is_said_to_last_its_ten_minutes() {
        let now = chrono::Utc::now();
        let made = now + chrono::Duration::minutes(xlarge_platform::identity::CODE_MINUTES)
            - chrono::Duration::milliseconds(40);
        assert_eq!(super::minutes_left(made, now), 10);
        assert_eq!(
            super::minutes_left(now + chrono::Duration::seconds(61), now),
            2
        );
        assert_eq!(super::minutes_left(now, now), 1, "never nought");
    }

    use super::*;

    #[tokio::test]
    async fn passkey_actions_use_the_public_door_and_count_each_refusal_once() {
        let db = Db::in_memory().await.expect("database");
        crate::provision_as(
            &db,
            xlarge_platform::tenant::NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
            None,
            None,
        )
        .await
        .expect("tenant");
        let origin = CanonicalOrigin::parse("https://acme.example.com").expect("origin");
        let started = call_at_origin(
            &db,
            "acme",
            "auth.passkey_start",
            serde_json::json!({}),
            None,
            "192.0.2.10",
            Some(&origin),
        )
        .await
        .expect("public start");
        assert!(started["ceremony"].is_string());
        assert_eq!(
            started["options"]["publicKey"]["allowCredentials"],
            serde_json::json!([])
        );
        let response = serde_json::json!({
            "id": "dW5rbm93bg", "rawId": "dW5rbm93bg", "type": "public-key",
            "response": {
                "authenticatorData": "", "clientDataJSON": "", "signature": "",
                "userHandle": null,
            },
            "clientExtensionResults": {},
        });
        for _ in 1..door::REFUSALS {
            let refused = call_at_origin(
                &db,
                "acme",
                "auth.passkey_finish",
                serde_json::json!({ "ceremony": "missing", "response": response.clone() }),
                None,
                "192.0.2.10",
                Some(&origin),
            )
            .await
            .expect_err("invalid assertion");
            assert_eq!(refused.code, "identity.bad_credentials");
        }
        let shut = call_at_origin(
            &db,
            "acme",
            "auth.passkey_start",
            serde_json::json!({}),
            None,
            "192.0.2.10",
            Some(&origin),
        )
        .await
        .expect_err("the twenty-first refusal shuts this caller's door");
        assert_eq!(shut.code, "auth.too_many_attempts");
        call_at_origin(
            &db,
            "acme",
            "auth.passkey_start",
            serde_json::json!({}),
            None,
            "192.0.2.11",
            Some(&origin),
        )
        .await
        .expect("the limit is per caller");
        for _ in 1..door::REFUSALS {
            call_at_origin(
                &db,
                "acme",
                "auth.passkey_start",
                serde_json::json!({}),
                None,
                "192.0.2.11",
                Some(&origin),
            )
            .await
            .expect("a ceremony start is counted but allowed up to the limit");
        }
        let shut = call_at_origin(
            &db,
            "acme",
            "auth.passkey_start",
            serde_json::json!({}),
            None,
            "192.0.2.11",
            Some(&origin),
        )
        .await
        .expect_err("unattended ceremony creation is limited too");
        assert_eq!(shut.code, "auth.too_many_attempts");
    }

    #[tokio::test]
    async fn passkey_sign_in_audit_names_session_and_credential_ids_only() {
        let db = Db::in_memory().await.expect("database");
        crate::provision_as(
            &db,
            xlarge_platform::tenant::NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
            None,
            None,
        )
        .await
        .expect("tenant");
        let handle = context::door(&db, "acme").await.expect("handle");
        let user = identity::create_user(
            &handle,
            identity::NewUser {
                email: "owner@example.com".into(),
                name: "Owner".into(),
                role: identity::Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("user");
        let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password")
            .await
            .expect("session");
        let principal = identity::authenticate(&handle, &grant.token)
            .await
            .expect("principal");
        let session = principal.session.expect("session id");
        handle
            .conn()
            .query(
                "CREATE type::record('passkey', 'key') SET
                   user = type::record('app_user', $user), credential_key = $credential_key,
                   credential = $credential, counter = 0, name = 'Key',
                   created_at = time::now(), last_used_at = NONE, revoked_at = NONE;
                 UPDATE type::record('session', $session_id) SET passkey = type::record('passkey', 'key')",
            )
            .bind(("user", user.id.clone()))
            .bind(("credential_key", "credential-id-that-must-not-leak"))
            .bind(("credential", "public-key-that-must-not-leak"))
            .bind(("session_id", session.clone()))
            .await
            .expect("credential fixture")
            .check()
            .expect("credential fixture");
        note_signed_in(&handle, "acme", &grant, "passkey").await;

        let entries = audit::all(&handle).await.expect("audit");
        let entry = entries
            .iter()
            .find(|entry| entry.action == "auth.signed_in")
            .expect("sign-in event");
        let input = entry.input.as_ref().expect("internal ids");
        assert_eq!(entry.actor, user.id);
        assert_eq!(input["session"], session);
        assert_eq!(input["passkey"], "key");
        let text = serde_json::to_string(&entries).expect("audit JSON");
        assert!(!text.contains(&grant.token));
        assert!(!text.contains("credential-id-that-must-not-leak"));
        assert!(!text.contains("public-key-that-must-not-leak"));
    }

    #[test]
    fn the_list_of_what_needs_no_session_is_short_and_deliberate() {
        // This test exists to be annoying. A new name here is a new way into
        // the product without a session, and it should cost a conversation.
        assert_eq!(PUBLIC.len(), 14);
        for action in PUBLIC {
            // The door's own, and the three conversations it has cost: a
            // customer following the link the laboratory sent them
            // (customer_portal), a subcontractor following the link the
            // workshop gave them (subcontracting), and an applicant opening
            // and answering a job survey (recruitment). Each reaches that
            // one party's rows and nothing else.
            assert!(
                action.starts_with("auth.")
                    || action == "customer_portal.open"
                    || action == "subcontracting.portal_open"
                    || action == "recruitment.survey_open"
                    || action == "recruitment.survey_answer",
                "{action}"
            );
            assert!(is_public(action));
        }
        assert!(!is_public("partners.list"));
        assert!(!is_public("auth.anything_else"));
    }
}
