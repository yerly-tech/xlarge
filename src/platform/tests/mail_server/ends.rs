//! What speaks for an account ends with what opened it: a connector, an
//! authenticator app, a key, a browser that is told, a report that is sent and
//! a rule that runs. Then an owner who is one no more, and an owner nobody who
//! can still get in could let in.

use serde_json::json;
use xlarge_platform::connector::{self, Asked};
use xlarge_platform::identity::{Credential, Opened};
use xlarge_platform::{lending, permission};

use super::*;

/// What stays when an owner hands over, and what ends.
#[path = "leaves.rs"]
mod leaves;

const CALLBACK: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "a-verifier-long-enough-to-be-one-of-forty-three-characters";
const RAISED: Change = Change::Direct(Role::Owner);

async fn page(ready: &Ready, by: &Ctx, id: &str) -> Result<serde_json::Value> {
    ready.call(by, "identity.person", json!({"id": id})).await
}

async fn opens(ready: &Ready, token: &str) -> bool {
    identity::authenticate(&ready.handle, token).await.is_ok()
}

/// The registry a program's consent needs beside the people's own.
pub(super) async fn with_connectors(ready: &Ready) -> Result<Registry> {
    connector::configure(connector::Server {
        open: true,
        domain: None,
        port: 0,
        hosted: false,
    });
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    registry.add(lending::definitions())?;
    registry.add(connector::definitions())?;
    registry.add(mail_server::definitions())?;
    registry.lend_reading()?;
    let set = registry
        .call(&ready.owner, "agents.connector", json!({}))
        .await?;
    registry
        .call(
            &ready.owner,
            "agents.set_connector",
            json!({"open": true, "version": set["setting"]["version"]}),
        )
        .await?;
    Ok(registry)
}

pub(super) struct Program {
    client: String,
    tokens: connector::Tokens,
}

/// The person signed in here agrees that a program reads for them.
pub(super) async fn agrees(ready: &Ready, registry: &Registry, there: &Ctx) -> Result<Program> {
    let handle = &ready.handle;
    let client = connector::register(handle, "Claude", &[CALLBACK.to_string()]).await?;
    let request = connector::ask(
        handle,
        &Asked {
            client: client.id.clone(),
            redirect_uri: CALLBACK.into(),
            state: None,
            challenge: connector::challenge_of(VERIFIER),
            issuer: "https://acme.lab.example".into(),
            scopes: vec![connector::READ_SCOPE.into()],
        },
    )
    .await?;
    let agreed = registry
        .call(there, "agents.connect", json!({"id": request}))
        .await?;
    let link = agreed["secretLink"].as_str().expect("a link");
    let code = link
        .split(['?', '&'])
        .find_map(|part| part.strip_prefix("code="))
        .expect("a code");
    // The screen is told of the sets that were lent, and of nothing else.
    let shown = agreed["connector"]["lendings"].as_array().expect("sets");
    assert_eq!(shown.len(), 1, "{agreed}");
    Ok(Program {
        tokens: connector::exchange(handle, code, &client.id, CALLBACK, VERIFIER).await?,
        client: client.id,
    })
}

/// What the program's next token may do, or why there is none.
pub(super) async fn next_role(ready: &Ready, program: &Program) -> Result<Role> {
    let next = connector::refresh(
        &ready.handle,
        &program.tokens.refresh_token,
        &program.client,
    )
    .await?;
    Ok(identity::authenticate(&ready.handle, &next.access_token)
        .await?
        .role)
}

async fn session_of(ready: &Ready, email: &str, password: &str) -> Result<Ctx> {
    let grant = identity::sign_in(&ready.handle, email, password).await?;
    as_them(ready, &grant.token).await
}

/// Somebody who came in by a code sent to them and chose their own password.
async fn on_their_own(ready: &Ready, email: &str, role: Role) -> Result<Account> {
    let (who, _) = joins(ready, &ready.owner, email, role).await?;
    let code = mailed(ready, email).await?;
    let grant = identity::sign_in_with_code(&ready.handle, email, &code).await?;
    chooses(ready, &grant.token).await?;
    Ok(who)
}

#[test]
fn a_program_lent_to_in_a_marked_session_ends_with_the_mark() {
    deep(|| async {
        let ready = ready().await?;
        let registry = with_connectors(&ready).await?;
        for (n, change) in [
            RAISED,
            Change::Approved(Role::Manager),
            Change::Direct(Role::Operator),
            Change::Permission,
        ]
        .into_iter()
        .enumerate()
        {
            let email = format!("wired-{n}@acme.com");
            let (who, _) = joins(&ready, &ready.manager, &email, Role::Staff).await?;
            given_a_password(&ready, &ready.manager, &who.email).await?;
            let there = session_of(&ready, &who.email, PASSWORD).await?;
            let program = agrees(&ready, &registry, &there).await?;
            assert!(opens(&ready, &program.tokens.access_token).await);
            happens(&ready, &who, change).await?;
            assert!(
                !opens(&ready, &program.tokens.access_token).await,
                "{change:?}: the access token"
            );
            let next = next_role(&ready, &program).await;
            let refused = next.expect_err("the refresh token").code;
            assert_eq!(refused, "oauth.invalid_grant", "{change:?}");
        }
        // A step down ends nothing that was lent, as it ends no password.
        let (who, _) = joins(&ready, &ready.manager, "down@acme.com", Role::Operator).await?;
        given_a_password(&ready, &ready.manager, &who.email).await?;
        let there = session_of(&ready, &who.email, PASSWORD).await?;
        let program = agrees(&ready, &registry, &there).await?;
        happens(&ready, &who, Change::Direct(Role::Staff)).await?;
        assert_eq!(next_role(&ready, &program).await?, Role::Staff);
        Ok(())
    });
}

#[test]
fn a_program_holds_the_smaller_of_what_was_lent_and_what_is() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let registry = with_connectors(&ready).await?;
        for (n, (was, becomes, holds)) in [
            (Role::Staff, Role::Owner, Role::Staff),
            (Role::Manager, Role::Owner, Role::Manager),
            (Role::Manager, Role::Operator, Role::Operator),
            // Each does what the other may not: what both may is staff's.
            (Role::Operator, Role::Accountant, Role::Staff),
        ]
        .into_iter()
        .enumerate()
        {
            let email = format!("own-program-{n}@acme.com");
            let who = on_their_own(&ready, &email, was).await?;
            let there = session_of(&ready, &email, OWN).await?;
            let program = agrees(&ready, &registry, &there).await?;
            assert_eq!(
                identity::authenticate(handle, &program.tokens.access_token)
                    .await?
                    .role,
                was
            );
            happens(&ready, &who, Change::Direct(becomes)).await?;
            assert_eq!(next_role(&ready, &program).await?, holds, "{was} {becomes}");
        }
        // A permission given later is not in what was lent before it, and one
        // the person had on that day is.
        let who = on_their_own(&ready, "plus@acme.com", Role::Staff).await?;
        let before = agrees(
            &ready,
            &registry,
            &session_of(&ready, &who.email, OWN).await?,
        )
        .await?;
        happens(&ready, &who, Change::Permission).await?;
        let after = agrees(
            &ready,
            &registry,
            &session_of(&ready, &who.email, OWN).await?,
        )
        .await?;
        for (program, has) in [(&before, false), (&after, true)] {
            let next =
                connector::refresh(handle, &program.tokens.refresh_token, &program.client).await?;
            let agent = identity::authenticate(handle, &next.access_token).await?;
            assert_eq!(permission::allows_for(&agent, "identity.write"), has);
        }
        // And an owner's authority lent to a manager later.
        let who = on_their_own(&ready, "deputy@acme.com", Role::Manager).await?;
        let there = session_of(&ready, &who.email, OWN).await?;
        let program = agrees(&ready, &registry, &there).await?;
        happens(&ready, &who, Change::Delegation).await?;
        let agent = identity::authenticate(handle, &program.tokens.access_token).await?;
        assert!(!permission::allows_for(&agent, "platform.admin"));
        Ok(())
    });
}

/// A program agreed to before this was written down says neither who else
/// held the session nor what the role was: it ends when the account is given
/// more, and not before.
#[test]
fn a_program_from_an_earlier_build_ends_when_the_account_is_given_more() {
    deep(|| async {
        let ready = ready().await?;
        let registry = with_connectors(&ready).await?;
        let who = on_their_own(&ready, "earlier@acme.com", Role::Staff).await?;
        let there = session_of(&ready, &who.email, OWN).await?;
        let program = agrees(&ready, &registry, &there).await?;
        sql(
            &ready,
            "LET $was = (SELECT * FROM connector WHERE person = $id)[0];
             DELETE $was.id;
             CREATE $was.id CONTENT {
                 person: $was.person, client: $was.client, name: $was.name,
                 redirect_host: $was.redirect_host, lending: $was.lending,
                 rights: $was.rights, connected_at: $was.connected_at };",
            &who.id,
        )
        .await?;
        assert!(opens(&ready, &program.tokens.access_token).await);
        happens(&ready, &who, RAISED).await?;
        assert!(next_role(&ready, &program).await.is_err());
        Ok(())
    });
}

/// How an owner stops being one.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Leaves {
    Lowered,
    LoweredWithAYes,
    Closed,
    ClosedWithAYes,
    Erased,
}

async fn leaves(ready: &Ready, who: &Account, how: Leaves) -> Result<()> {
    let email = json!({"email": who.email});
    match how {
        Leaves::Lowered => role_becomes(ready, &ready.owner, &who.email, "staff").await,
        Leaves::LoweredWithAYes => happens(ready, who, Change::Approved(Role::Manager)).await,
        Leaves::Closed => ready
            .call(&ready.owner, "identity.disable", email)
            .await
            .map(|_| ()),
        Leaves::ClosedWithAYes => {
            let effect = xlarge_platform::actions::sensitive_effects()
                .into_iter()
                .find(|effect| effect.action == "identity.disable")
                .expect("closing an account can wait for a yes");
            ready
                .handle
                .guarded(effect.body)
                .bind("about", &who.id)
                .bind("input", email)
                .run()
                .await
                .map(|_| ())
        }
        Leaves::Erased => identity::delete_account(&ready.handle, &who.id).await,
    }
}

#[test]
fn what_a_former_owner_holds_ends_with_their_ownership() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let registry = with_connectors(&ready).await?;
        for (n, how) in [
            Leaves::Lowered,
            Leaves::LoweredWithAYes,
            Leaves::Closed,
            Leaves::ClosedWithAYes,
            Leaves::Erased,
        ]
        .into_iter()
        .enumerate()
        {
            let setter = on_their_own(&ready, &format!("setter-{n}@acme.com"), Role::Owner).await?;
            let by = session_of(&ready, &setter.email, OWN).await?;
            // A manager an owner's authority is lent to, an owner, and
            // somebody with a permission more.
            let mut opened = Vec::new();
            for (what, role) in [
                ("lent", Role::Manager),
                ("peer", Role::Owner),
                ("more", Role::Staff),
            ] {
                let email = format!("{what}-{n}@acme.com");
                let (who, code) = joins(&ready, &by, &email, role).await?;
                given_a_password(&ready, &by, &email).await?;
                match what {
                    "lent" => happens(&ready, &who, Change::Delegation).await?,
                    "more" => happens(&ready, &who, Change::Permission).await?,
                    _ => {}
                }
                let grant = identity::sign_in(handle, &email, PASSWORD).await?;
                let there = as_them(&ready, &grant.token).await?;
                let sid = there.principal().session.clone().expect("a session");
                register_finished(handle, &sid, email.as_bytes()).await?;
                let program = agrees(&ready, &registry, &there).await?;
                let theirs = a_key(&there, &email).await.ok();
                opened.push((who, code, grant.token, program, theirs));
            }
            // Beside them: a plain colleague, and one with a password of
            // their own whom the setter only made a key for.
            let (plain, _) =
                joins(&ready, &by, &format!("plain-{n}@acme.com"), Role::Staff).await?;
            given_a_password(&ready, &by, &plain.email).await?;
            let own = on_their_own(&ready, &format!("own-{n}@acme.com"), Role::Manager).await?;
            let own_session = identity::sign_in(handle, &own.email, OWN).await?.token;
            let made = a_key(&by, &own.email).await?;
            assert!(opens(&ready, &made).await);

            leaves(&ready, &setter, how).await?;

            for (who, code, token, program, theirs) in &opened {
                let email = &who.email;
                assert!(
                    identity::sign_in_with_code(handle, email, code)
                        .await
                        .is_err(),
                    "{how:?}: the code shown for {email}"
                );
                assert!(
                    identity::sign_in(handle, email, PASSWORD).await.is_err(),
                    "{how:?}: the password of {email}"
                );
                assert!(
                    !opens(&ready, token).await,
                    "{how:?}: the session of {email}"
                );
                assert!(
                    authenticate_with(handle, email.as_bytes(), 0)
                        .await
                        .is_err(),
                    "{how:?}: the passkey of {email}"
                );
                assert!(
                    next_role(&ready, program).await.is_err(),
                    "{how:?}: the program of {email}"
                );
                if let Some(key) = theirs {
                    assert!(!opens(&ready, key).await, "{how:?}: the key of {email}");
                }
                // And they come back as anybody nothing opens the door to.
                assert_eq!(presses_until_in(&ready, who).await?, Some(1), "{email}");
            }
            assert!(!opens(&ready, &made).await, "{how:?}: the key they made");
            assert!(
                opens(&ready, &own_session).await,
                "{how:?}: another's own session"
            );
            identity::sign_in(handle, &own.email, OWN).await?;
            identity::sign_in(handle, &plain.email, PASSWORD).await?;
        }
        Ok(())
    });
}

/// An owner's mark is spared by a permission only while they are one: a
/// closed owner still has the role.
#[test]
fn a_closed_owners_mark_is_not_spared() {
    deep(|| async {
        let ready = ready().await?;
        let setter = on_their_own(&ready, "gone@acme.com", Role::Owner).await?;
        let by = session_of(&ready, &setter.email, OWN).await?;
        let (plain, _) = joins(&ready, &by, "later@acme.com", Role::Staff).await?;
        given_a_password(&ready, &by, &plain.email).await?;
        leaves(&ready, &setter, Leaves::Closed).await?;
        happens(&ready, &plain, Change::Permission).await?;
        assert!(
            identity::sign_in(&ready.handle, &plain.email, PASSWORD)
                .await
                .is_err()
        );
        Ok(())
    });
}

/// The other owner's only way in is a password the leaving one knows. It
/// would end, and nobody would be left: the owner stays one until somebody
/// else can get in.
#[test]
fn an_owner_stays_one_until_another_can_get_in_on_their_own() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let (second, _) = joins(&ready, &ready.owner, "heir@acme.com", Role::Owner).await?;
        given_a_password(&ready, &ready.owner, &second.email).await?;
        let inside = identity::sign_in(handle, &second.email, PASSWORD)
            .await?
            .token;
        let mine = ready.owner.principal().user.clone();
        let refused = role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await;
        assert_eq!(
            refused.expect_err("nobody is left").code,
            "identity.last_owner"
        );
        // Refused whole: nothing of theirs ended.
        assert!(opens(&ready, &inside).await);
        // The page offers what the act would allow.
        let shown = page(&ready, &ready.owner, &mine).await?;
        assert_eq!(shown["roles"], json!(["owner"]), "{shown}");
        // With a code of their own they choose a password only they know.
        let code = mailed(&ready, &second.email).await?;
        let grant = identity::sign_in_with_code(handle, &second.email, &code).await?;
        chooses(&ready, &grant.token).await?;
        let shown = page(&ready, &ready.owner, &mine).await?;
        assert!(
            shown["roles"]
                .as_array()
                .is_some_and(|roles| roles.len() == 5)
        );
        role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await?;
        identity::sign_in(handle, &second.email, OWN).await?;
        Ok(())
    });
}

/// An owner whose sign-in waits for its second step is not in.
#[test]
fn an_owner_who_never_came_in_is_no_other_owner() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let (who, code) = joins(&ready, &ready.owner, "half@acme.com", Role::Owner).await?;
        let (held, _) =
            identity::sign_in_for_a_second_step(handle, &who.email, Credential::Code(&code)).await;
        held?;
        let refused = role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await;
        assert_eq!(
            refused.expect_err("nobody is left").code,
            "identity.last_owner"
        );
        Ok(())
    });
}

#[test]
fn two_owners_with_nothing_are_warned_and_told_of_the_server() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let (one, first) = joins(&ready, &ready.owner, "one@acme.com", Role::Owner).await?;
        let (two, second) = joins(&ready, &ready.owner, "two@acme.com", Role::Owner).await?;
        let first = identity::sign_in_with_code(handle, &one.email, &first).await?;
        let second = identity::sign_in_with_code(handle, &two.email, &second).await?;
        // Another owner with a password lets either in: nobody is warned.
        for who in [&one, &two] {
            let shown = page(&ready, &ready.owner, &who.id).await?;
            assert_ne!(shown["needsTheServer"], true, "{shown}");
        }
        role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await?;
        let me = as_them(&ready, &first.token).await?;
        // Both in, and neither with a way back: each is warned.
        for who in [&one, &two] {
            let shown = page(&ready, &me, &who.id).await?;
            assert_eq!(shown["needsTheServer"], true, "{shown}");
        }
        // One is out: the other, still in, shows them a code.
        identity::revoke_token(handle, &second.token).await?;
        let shown = page(&ready, &me, &two.id).await?;
        assert_eq!(shown["needsFreshCode"], true, "{shown}");
        assert_ne!(shown["needsTheServer"], true, "{shown}");
        let shown = page(&ready, &me, &one.id).await?;
        assert_eq!(shown["needsTheServer"], true, "{shown}");
        // Both are out: whoever reads the page is told of the server.
        identity::revoke_token(handle, &first.token).await?;
        for who in [&one, &two] {
            let shown = page(&ready, &ready.manager, &who.id).await?;
            assert_eq!(shown["needsTheServer"], true, "{shown}");
            assert_ne!(shown["needsFreshCode"], true, "{shown}");
        }
        // What the server prints opens one, who then shows the other a code.
        let code = mailed(&ready, &one.email).await?;
        let grant = identity::sign_in_with_code(handle, &one.email, &code).await?;
        chooses(&ready, &grant.token).await?;
        let me = session_of(&ready, &one.email, OWN).await?;
        let shown = page(&ready, &me, &two.id).await?;
        assert_eq!(shown["needsFreshCode"], true, "{shown}");
        Ok(())
    });
}

fn unbase32(text: &str) -> Vec<u8> {
    let (mut bits, mut held, mut out) = (0u32, 0u32, Vec::new());
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'2'..=b'7' => c - b'2' + 26,
            _ => break,
        };
        held = (held << 5) | u32::from(value);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from(held >> bits).expect("eight bits"));
            held &= (1 << bits) - 1;
        }
    }
    out
}

/// An app set up on the way in, with a password or a code: its secret, and
/// the session it opened.
pub(super) async fn sets_up_an_app(
    ready: &Ready,
    email: &str,
    offered: Credential<'_>,
) -> Result<(Vec<u8>, String)> {
    let handle = &ready.handle;
    let (held, _) = identity::sign_in_for_a_second_step(handle, email, offered).await;
    let held = held?;
    let setup = second_step::setup(handle, &KEY, &held.token, "XL").await?;
    let secret = setup.link.split("secret=").nth(1).expect("a secret");
    let secret = unbase32(secret.split('&').next().expect("a secret"));
    let now = Utc::now();
    let code = format!(
        "{:06}",
        second_step::code_at(&secret, second_step::step_of(now))
    );
    let grant = second_step::finish(handle, &KEY, &held.token, &code, now).await?;
    Ok((secret, grant.token))
}

#[test]
fn an_app_set_up_in_a_marked_session_ends_with_the_mark() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        for (n, change) in [RAISED, Change::Permission].into_iter().enumerate() {
            let email = format!("app-{n}@acme.com");
            let (who, _) = joins(&ready, &ready.manager, &email, Role::Staff).await?;
            given_a_password(&ready, &ready.manager, &email).await?;
            sets_up_an_app(&ready, &email, Credential::Password(PASSWORD)).await?;
            assert!(second_step::has_app(handle, &who.id).await?);
            happens(&ready, &who, change).await?;
            assert!(!second_step::has_app(handle, &who.id).await?, "{change:?}");
            // One press, and the code alone opens the account.
            assert_eq!(presses_until_in(&ready, &who).await?, Some(1));
        }
        // Turned on from the account's own page, in such a session.
        let (who, _) = joins(&ready, &ready.manager, "turned-on@acme.com", Role::Staff).await?;
        given_a_password(&ready, &ready.manager, &who.email).await?;
        let there = session_of(&ready, &who.email, PASSWORD).await?;
        let sid = there.principal().session.clone().expect("a session");
        let user = identity::get_by_id(handle, &who.id).await?;
        let setup = second_step::setup_own(handle, &user, &sid).await?;
        let secret = setup.link.split("secret=").nth(1).expect("a secret");
        let secret = unbase32(secret.split('&').next().expect("a secret"));
        let now = Utc::now();
        let code = format!(
            "{:06}",
            second_step::code_at(&secret, second_step::step_of(now))
        );
        second_step::turn_on(handle, &user, &sid, &code, now).await?;
        happens(&ready, &who, RAISED).await?;
        assert!(!second_step::has_app(handle, &who.id).await?);
        // The person's own app stays theirs.
        let who = on_their_own(&ready, "own-app@acme.com", Role::Staff).await?;
        let (secret, _) = sets_up_an_app(&ready, &who.email, Credential::Password(OWN)).await?;
        happens(&ready, &who, RAISED).await?;
        assert!(second_step::has_app(handle, &who.id).await?);
        let (held, _) =
            identity::sign_in_as_asked(handle, &who.email, Credential::Password(OWN)).await;
        let Opened::Waiting(held) = held? else {
            panic!("the app is not asked for")
        };
        let now = Utc::now();
        let code = format!(
            "{:06}",
            second_step::code_at(&secret, second_step::step_of(now) + 1)
        );
        second_step::finish(handle, &KEY, &held.token, &code, now).await?;
        Ok(())
    });
}

/// An app of the person's own that is lost stands behind every fresh code.
#[test]
fn an_app_in_the_way_is_named_with_what_helps() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let (who, _) = joins(&ready, &ready.owner, "lost-app@acme.com", Role::Owner).await?;
        let code = mailed(&ready, &who.email).await?;
        let (_, inside) = sets_up_an_app(&ready, &who.email, Credential::Code(&code)).await?;
        let shown = page(&ready, &ready.owner, &who.id).await?;
        assert_ne!(shown["asksForTheApp"], true, "somebody who is in: {shown}");
        identity::revoke_token(handle, &inside).await?;
        // The code shown when they were invited has run out by now.
        sql(
            &ready,
            "UPDATE login_code SET expires_at = time::now() - 1m
                 WHERE user = type::record('app_user', $id);",
            &who.id,
        )
        .await?;
        let shown = page(&ready, &ready.owner, &who.id).await?;
        assert_eq!(shown["needsFreshCode"], true, "{shown}");
        assert_eq!(shown["asksForTheApp"], true, "{shown}");
        assert_eq!(shown["secondStep"], true, "the button beside it: {shown}");
        // What it names: an owner's reset, and then the code alone is enough.
        ready
            .call(
                &ready.owner,
                "identity.second_step_reset",
                json!({"id": who.id}),
            )
            .await?;
        let shown = page(&ready, &ready.owner, &who.id).await?;
        assert_ne!(shown["asksForTheApp"], true, "{shown}");
        assert_eq!(presses_until_in(&ready, &who).await?, Some(1));

        // The same for an owner nobody here may let in: the server's reset.
        let code = mailed(&ready, &who.email).await?;
        let (_, inside) = sets_up_an_app(&ready, &who.email, Credential::Code(&code)).await?;
        role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await?;
        identity::revoke_token(handle, &inside).await?;
        // The one the shown code opened is theirs, and they leave it too.
        sql(
            &ready,
            "UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $id) AND revoked_at IS NONE;",
            &who.id,
        )
        .await?;
        let shown = page(&ready, &ready.manager, &who.id).await?;
        assert_eq!(shown["needsTheServer"], true, "{shown}");
        assert_eq!(shown["appNeedsTheServer"], true, "{shown}");
        assert_ne!(shown["asksForTheApp"], true, "no owner is left to reset it");
        second_step::reset(handle, &who.email).await?;
        let shown = page(&ready, &ready.manager, &who.id).await?;
        assert_eq!(shown["needsTheServer"], true, "{shown}");
        assert_ne!(shown["appNeedsTheServer"], true, "{shown}");
        Ok(())
    });
}

#[test]
fn a_key_is_made_for_oneself_or_for_somebody_below() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let mut registry = Registry::new();
        registry.add(apikeys::definitions())?;
        let add = |by: Ctx, person: &'static str| {
            let registry = &registry;
            async move {
                registry
                    .call(&by, "apikeys.add", json!({"name": "k", "person": person}))
                    .await
            }
        };
        let deputy = identity::get_user(handle, "manager@acme.com").await?;
        ready
            .call(&ready.owner, "identity.delegate", json!({"id": deputy.id}))
            .await?;
        let them = session_of(&ready, "manager@acme.com", PASSWORD).await?;
        joins(&ready, &ready.owner, "peer@acme.com", Role::Owner).await?;
        joins(&ready, &ready.owner, "below@acme.com", Role::Staff).await?;
        let (more, _) = joins(&ready, &ready.owner, "given@acme.com", Role::Staff).await?;
        happens(&ready, &more, Change::Permission).await?;

        // Not for the owner who lent, nor for any other.
        for owner in ["owner@acme.com", "peer@acme.com"] {
            let refused = add(them.clone(), owner).await.expect_err(owner);
            assert_eq!(refused.status, 403, "{owner}: {refused:?}");
        }
        assert!(add(them.clone(), "given@acme.com").await.is_err());
        add(them.clone(), "below@acme.com").await?;
        // Nor by one owner for another.
        assert!(add(ready.owner.clone(), "peer@acme.com").await.is_err());
        for below in [
            "owner@acme.com",
            "manager@acme.com",
            "below@acme.com",
            "given@acme.com",
        ] {
            add(ready.owner.clone(), below).await?;
        }
        // Their own, which speaks as the manager they are once it is recalled.
        let own = add(them, "manager@acme.com").await?;
        ready
            .call(&ready.owner, "identity.recall", json!({"id": deputy.id}))
            .await?;
        let own = identity::authenticate(handle, own["secret"].as_str().expect("a key")).await?;
        assert!(!permission::allows_for(&own, "platform.admin"));

        // One a delegate made for an owner before this was asked opens nothing.
        let owner = identity::get_user(handle, "owner@acme.com").await?;
        let made = a_key(&ready.owner, "owner@acme.com").await?;
        assert!(opens(&ready, &made).await);
        handle
            .guarded(
                "LET $was = (SELECT * FROM api_key WHERE secret_hash = $hash)[0];
                 DELETE $was.id;
                 CREATE $was.id CONTENT { name: $was.name, user: $was.user,
                     secret_hash: $was.secret_hash,
                     created_by: type::record('app_user', $by) };",
            )
            .bind("hash", identity::digest_of(&made))
            .bind("by", &deputy.id)
            .run()
            .await?;
        assert!(!opens(&ready, &made).await, "{}", owner.email);
        Ok(())
    });
}

#[test]
fn somebody_with_no_account_or_no_name_is_somebody_else() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        // The support console gave the password.
        let (who, _) = joins(&ready, &ready.manager, "console@acme.com", Role::Staff).await?;
        let console = Ctx::system(&ready.db, &Store::in_memory(), "acme")
            .await?
            .acting_for("console", "7")?;
        given_a_password(&ready, &console, &who.email).await?;
        let there = session_of(&ready, &who.email, PASSWORD).await?;
        let key = a_key(&there, &who.email).await?;
        assert!(opens(&ready, &key).await);
        happens(&ready, &who, RAISED).await?;
        assert!(!opens(&ready, &key).await, "the key outlived the promotion");

        // A code an earlier build kept: one row an account, nobody named.
        for (n, change) in [RAISED, Change::Permission].into_iter().enumerate() {
            let email = format!("old-{n}@acme.com");
            let (who, _) = joins(&ready, &ready.manager, &email, Role::Staff).await?;
            handle
                .guarded(
                    "DELETE login_code WHERE user = type::record('app_user', $id);
                     CREATE type::record('login_code', 'invite-' + $id) SET
                         user = type::record('app_user', $id), code_hash = $hash,
                         expires_at = time::now() + 10m;",
                )
                .bind("id", &who.id)
                .bind("hash", identity::digest_of("invitation\nstaff\n123456"))
                .run()
                .await?;
            let grant = identity::sign_in_with_code(handle, &email, "123456").await?;
            let there = as_them(&ready, &grant.token).await?;
            let key = a_key(&there, &email).await?;
            assert!(opens(&ready, &key).await);
            happens(&ready, &who, change).await?;
            assert!(!opens(&ready, &key).await, "{change:?}");
        }
        Ok(())
    });
}

/// What an account leaves running: a browser that is told, a report that is
/// sent and a rule that runs as its person.
async fn leaves_running(ready: &Ready, id: &str) -> Result<()> {
    sql(
        ready,
        "LET $me = type::record('app_user', $id);
         CREATE push_subscription SET user = $me, endpoint = 'https://push/' + $id,
             p256dh = 'k', set_at = time::now();
         CREATE report_schedule SET title = 't', surface = 's', screen = 's',
             language = 'en', recipients = ['a@acme.com'], every = 'day', hour = 1,
             next_at = time::now() + 1d, made_by = $me;
         CREATE automation_rule SET name = 'n', owner = $me, model = 'm',
             trigger = 'created';",
        id,
    )
    .await
}

/// Which of the three still are.
async fn still_running(ready: &Ready, id: &str) -> Result<serde_json::Value> {
    let left: Option<serde_json::Value> = ready
        .handle
        .guarded(
            "LET $me = type::record('app_user', $id);
             RETURN {
                 told: array::len(SELECT VALUE id FROM push_subscription WHERE user = $me) > 0,
                 sent: (SELECT VALUE active FROM report_schedule WHERE made_by = $me)[0],
                 ruled: (SELECT VALUE enabled FROM automation_rule WHERE owner = $me)[0]
             };",
        )
        .bind("id", id)
        .run()
        .await?
        .answer()?;
    Ok(left.unwrap_or_default())
}

#[test]
fn what_was_left_running_stops_when_somebody_else_could_have_left_it() {
    deep(|| async {
        let ready = ready().await?;
        for (n, (own, change, runs)) in [
            (false, RAISED, false),
            (false, Change::Permission, false),
            (false, Change::Direct(Role::Staff), true),
            (true, RAISED, true),
        ]
        .into_iter()
        .enumerate()
        {
            let email = format!("runs-{n}@acme.com");
            let who = if own {
                on_their_own(&ready, &email, Role::Operator).await?
            } else {
                let (who, _) = joins(&ready, &ready.manager, &email, Role::Operator).await?;
                given_a_password(&ready, &ready.manager, &email).await?;
                session_of(&ready, &email, PASSWORD).await?;
                who
            };
            leaves_running(&ready, &who.id).await?;
            happens(&ready, &who, change).await?;
            assert_eq!(
                still_running(&ready, &who.id).await?,
                json!({"told": runs, "sent": runs, "ruled": runs}),
                "{change:?}, own {own}"
            );
        }
        Ok(())
    });
}

#[path = "ownership.rs"]
mod ownership;

#[path = "at_once.rs"]
mod at_once;

#[path = "lent.rs"]
mod lent;
