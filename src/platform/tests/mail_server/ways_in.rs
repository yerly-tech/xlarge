//! Every way into an account, before and after the account is given more or
//! less: which are held and which are lost is the table in
//! `docs/platform-auth.md`, and it is run here line by line. Then everybody
//! who lost every way in is walked back through the person's page.

use xlarge_platform::apikeys::{self, NewKey};
use xlarge_platform::identity::Credential;
use xlarge_platform::{passkey, reset};

use super::vectors::{authenticate_with, register_finished};
use super::*;

/// What speaks for an account beside its ways in, and who is left to help.
#[path = "ends.rs"]
mod ends;

const OWN: &str = "one I chose myself";

/// A debug build's futures are deep: the walk has a stack of its own.
fn deep<F>(walk: impl FnOnce() -> F + Send + 'static)
where
    F: std::future::Future<Output = Result<()>>,
{
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime")
                .block_on(walk())
        })
        .expect("a thread")
        .join()
        .expect("the walk does not panic")
        .expect("the walk ends well");
}

/// Who may hold what opened the session, beside its person.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Holder {
    Nobody,
    Manager,
    Owner,
}
use Holder::{Manager, Nobody, Owner};

/// What the account is given, and how.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    /// A role, by an owner at once.
    Direct(Role),
    /// A role, through the approver's transaction.
    Approved(Role),
    Permission,
    Delegation,
}

/// The document's three columns.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Down,
    Up,
    Lent,
}

fn kind_of(was: Role, change: Change) -> Kind {
    match change {
        Change::Permission | Change::Delegation => Kind::Lent,
        Change::Direct(becomes) | Change::Approved(becomes) => match (was, becomes) {
            (Role::Owner, _) | (_, Role::Staff) => Kind::Down,
            (Role::Manager, Role::Operator | Role::Accountant) => Kind::Down,
            // An operator and an accountant each do what the other may not.
            _ => Kind::Up,
        },
    }
}

/// The table: a way in, who else holds it, and whether it is held after a step
/// down, after any other role, and after a permission or a delegation.
const TABLE: [(&str, Holder, [bool; 3]); 25] = [
    ("code shown", Manager, [false, false, false]),
    ("code by mail", Nobody, [false, false, false]),
    ("reset link", Nobody, [false, false, false]),
    ("password given", Manager, [true, false, false]),
    ("password given", Owner, [true, false, true]),
    ("password chosen", Nobody, [true, true, true]),
    ("password chosen", Manager, [true, false, false]),
    ("password chosen", Owner, [true, false, true]),
    ("passkey", Nobody, [true, true, true]),
    ("passkey", Manager, [true, false, false]),
    ("passkey", Owner, [true, false, true]),
    ("app", Nobody, [true, true, true]),
    ("app", Manager, [true, false, false]),
    ("app", Owner, [true, false, true]),
    ("program", Nobody, [true, true, true]),
    ("program", Manager, [true, false, false]),
    ("program", Owner, [true, false, true]),
    ("own key", Nobody, [true, true, true]),
    ("own key", Manager, [true, false, false]),
    ("own key", Owner, [true, true, true]),
    ("key made for them", Manager, [true, false, false]),
    ("key made for them", Owner, [true, true, true]),
    ("session", Nobody, [false, false, true]),
    ("session", Manager, [false, false, false]),
    ("session", Owner, [false, false, true]),
];

struct Account {
    email: String,
    id: String,
}

async fn as_them(ready: &Ready, token: &str) -> Result<Ctx> {
    Ctx::open(&ready.db, &Store::in_memory(), "acme", token).await
}

async fn mailed(ready: &Ready, email: &str) -> Result<String> {
    let code = identity::request_code(&ready.handle, email).await?;
    Ok(code.expect("a code").code)
}

/// Somebody invited, and the code shown for them.
async fn joins(ready: &Ready, by: &Ctx, email: &str, role: Role) -> Result<(Account, String)> {
    let made = ready
        .call(
            by,
            "identity.invite",
            serde_json::json!({"email": email, "role": role}),
        )
        .await?;
    Ok((
        Account {
            email: email.into(),
            id: made["id"].as_str().expect("an id").into(),
        },
        made["oneTimeCode"].as_str().expect("a code").into(),
    ))
}

/// A session of theirs that `holder` could have opened too: with a password
/// they gave, or with the code they were shown.
async fn a_session(
    ready: &Ready,
    who: &Account,
    code: &str,
    holder: Holder,
    by_code: bool,
) -> Result<String> {
    let email = &who.email;
    let by = match holder {
        Nobody => {
            let code = mailed(ready, email).await?;
            let grant = identity::sign_in_with_code(&ready.handle, email, &code).await?;
            return Ok(grant.token);
        }
        Manager => &ready.manager,
        Owner => &ready.owner,
    };
    if by_code {
        let grant = identity::sign_in_with_code(&ready.handle, email, code).await?;
        return Ok(grant.token);
    }
    given_a_password(ready, by, email).await?;
    Ok(identity::sign_in(&ready.handle, email, PASSWORD)
        .await?
        .token)
}

async fn chooses(ready: &Ready, token: &str) -> Result<()> {
    let me = as_them(ready, token).await?;
    ready
        .call(
            &me,
            "auth.change_password",
            serde_json::json!({"password": OWN}),
        )
        .await?;
    Ok(())
}

async fn a_key(by: &Ctx, person: &str) -> Result<String> {
    let made = apikeys::add(
        by,
        NewKey {
            name: "reader".into(),
            person: person.into(),
            expires_on: None,
        },
    )
    .await?;
    Ok(made.secret)
}

async fn happens(ready: &Ready, who: &Account, change: Change) -> Result<()> {
    match change {
        Change::Direct(role) => role_becomes(ready, &ready.owner, &who.email, role.as_str()).await,
        Change::Approved(role) => {
            let effect = xlarge_platform::actions::sensitive_effects()
                .into_iter()
                .find(|effect| effect.action == "identity.set_role")
                .expect("the role change can wait for a yes");
            ready
                .handle
                .guarded(effect.body)
                .bind("about", &who.id)
                .bind("input", serde_json::json!({"role": role}))
                .run()
                .await?;
            Ok(())
        }
        Change::Permission => {
            let asked = serde_json::json!({"id": who.id, "permission": "identity.write"});
            ready.call(&ready.owner, "identity.give", asked).await?;
            Ok(())
        }
        Change::Delegation => {
            let asked = serde_json::json!({"id": who.id});
            ready.call(&ready.owner, "identity.delegate", asked).await?;
            Ok(())
        }
    }
}

/// Everything one change does to one role, tried on accounts of its own: what
/// is held after it, by the names of the table.
async fn after(
    ready: &Ready,
    registry: &Registry,
    was: Role,
    change: Change,
    n: usize,
) -> Result<Vec<(&'static str, Holder, bool)>> {
    let handle = &ready.handle;
    let mut held = Vec::new();
    let by_code = matches!(change, Change::Approved(_));
    for holder in [Nobody, Manager, Owner] {
        // A manager lets no owner in.
        if holder == Manager && was == Role::Owner {
            continue;
        }
        let by = if holder == Manager {
            &ready.manager
        } else {
            &ready.owner
        };
        let email = |what: &str| format!("{what}-{n}-{holder:?}@acme.com").to_lowercase();

        // Nothing used yet: the codes and the link.
        let (waits, code) = joins(ready, by, &email("waits"), was).await?;
        let sent = mailed(ready, &waits.email).await?;
        let link = reset::ask(handle, &waits.email, &waits.email, Utc::now()).await?;
        let link = link.mail.expect("a link").token;
        // Used, and what was made inside.
        let (inside, first) = joins(ready, by, &email("inside"), was).await?;
        let token = a_session(ready, &inside, &first, holder, by_code).await?;
        let session = as_them(ready, &token).await?;
        let credential = email("key").into_bytes();
        let sid = session.principal().session.clone().expect("a session");
        register_finished(handle, &sid, &credential).await?;
        let own_key = a_key(&session, &inside.email).await?;
        let program = ends::agrees(ready, registry, &session).await?;
        // An owner's key is made by that owner alone.
        let their_key = if was == Role::Owner {
            None
        } else {
            Some(a_key(by, &inside.email).await?)
        };
        // The authenticator app set up on the way in.
        let (apped, first) = joins(ready, by, &email("apped"), was).await?;
        let sent_too = mailed(ready, &apped.email).await?;
        let offered = match holder {
            Nobody => Credential::Code(&sent_too),
            _ if by_code => Credential::Code(&first),
            _ => {
                given_a_password(ready, by, &apped.email).await?;
                Credential::Password(PASSWORD)
            }
        };
        ends::sets_up_an_app(ready, &apped.email, offered).await?;
        // The password chosen there.
        let (chose, first) = joins(ready, by, &email("chose"), was).await?;
        let there = a_session(ready, &chose, &first, holder, by_code).await?;
        chooses(ready, &there).await?;
        // The password given and never changed.
        let (given, _) = joins(ready, by, &email("given"), was).await?;
        if holder != Nobody {
            given_a_password(ready, by, &given.email).await?;
        }

        for who in [&waits, &inside, &chose, &given, &apped] {
            happens(ready, who, change).await?;
        }

        let opens = |email: &str, code: &str| {
            let (email, code) = (email.to_string(), code.to_string());
            async move {
                identity::sign_in_with_code(handle, &email, &code)
                    .await
                    .is_ok()
            }
        };
        if holder == Manager {
            held.push(("code shown", Manager, opens(&waits.email, &code).await));
        }
        if holder == Nobody {
            held.push(("code by mail", Nobody, opens(&waits.email, &sent).await));
            let link = reset::reset(handle, &link, OWN).await;
            held.push(("reset link", Nobody, link.is_ok()));
        } else {
            let password = identity::sign_in(handle, &given.email, PASSWORD).await;
            held.push(("password given", holder, password.is_ok()));
            if let Some(key) = &their_key {
                let key = identity::authenticate(handle, key).await;
                held.push(("key made for them", holder, key.is_ok()));
            }
        }
        let password = identity::sign_in(handle, &chose.email, OWN).await;
        held.push(("password chosen", holder, password.is_ok()));
        let session = identity::authenticate(handle, &token).await;
        held.push(("session", holder, session.is_ok()));
        let key = identity::authenticate(handle, &own_key).await;
        held.push(("own key", holder, key.is_ok()));
        let passkey = authenticate_with(handle, &credential, 0).await;
        held.push(("passkey", holder, passkey.is_ok()));
        let next = ends::next_role(ready, &program).await;
        held.push(("program", holder, next.is_ok()));
        let app = second_step::has_app(handle, &apped.id).await?;
        held.push(("app", holder, app));
    }
    Ok(held)
}

/// Every pair of roles, at once and approved, a permission and a delegation.
fn every_change() -> Vec<(Role, Change)> {
    let mut changes = Vec::new();
    for was in Role::ALL {
        for becomes in Role::ALL.into_iter().filter(|role| *role != was) {
            changes.push((was, Change::Direct(becomes)));
            changes.push((was, Change::Approved(becomes)));
        }
        if !matches!(was, Role::Owner | Role::Manager) {
            changes.push((was, Change::Permission));
        }
    }
    changes.push((Role::Manager, Change::Delegation));
    changes
}

#[test]
fn every_way_in_is_held_or_lost_as_the_document_says() {
    deep(|| async {
        let mut wrong = Vec::new();
        for (n, (was, change)) in every_change().into_iter().enumerate() {
            // Each direct or approved change needs a fresh sign-in. The whole
            // matrix can outlive the owner's proof on a slow machine.
            let ready = ready().await?;
            let registry = ends::with_connectors(&ready).await?;
            let column = kind_of(was, change) as usize;
            for (way, holder, held) in after(&ready, &registry, was, change, n).await? {
                let row = TABLE.iter().find(|row| row.0 == way && row.1 == holder);
                let says = row.expect("a row for every way in").2[column];
                if held != says {
                    wrong.push(format!(
                        "{was} {change:?}: {way}, held by {holder:?}: {held}, the table says {says}"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        Ok(())
    });
}

/// How somebody came to have nothing that opens their account.
const LOST: [&str; 15] = [
    "the code ran out",
    "raised",
    "raised with a yes",
    "lowered",
    "raised with a given password",
    "raised with a given password, locked",
    "raised with a given passkey",
    "a permission",
    "a delegation",
    "closed, raised and opened again",
    "signed out",
    "the session ran out",
    "every session ended",
    "the passkey revoked",
    "an owner signed out",
];

async fn sql(ready: &Ready, text: &'static str, id: &str) -> Result<()> {
    ready
        .handle
        .guarded(text)
        .bind("id", id)
        .run()
        .await
        .map(|_| ())
}

async fn loses_everything(ready: &Ready, how: &str, email: &str) -> Result<Account> {
    let handle = &ready.handle;
    let role = match how {
        "a delegation" => Role::Manager,
        "an owner signed out" => Role::Owner,
        "lowered" => Role::Operator,
        _ => Role::Staff,
    };
    let by = if role == Role::Owner {
        &ready.owner
    } else {
        &ready.manager
    };
    let (who, code) = joins(ready, by, email, role).await?;
    let raised = Change::Direct(Role::Owner);
    let joined = || identity::sign_in_with_code(handle, email, &code);
    match how {
        "the code ran out" => {
            sql(
                ready,
                "UPDATE login_code SET expires_at = time::now() - 1m
                     WHERE user = type::record('app_user', $id);",
                &who.id,
            )
            .await?;
        }
        "raised" | "raised with a yes" | "lowered" => {
            joined().await?;
            let change = match how {
                "raised" => raised,
                "lowered" => Change::Direct(Role::Staff),
                _ => Change::Approved(Role::Owner),
            };
            happens(ready, &who, change).await?;
        }
        "raised with a given password" | "raised with a given password, locked" => {
            given_a_password(ready, by, email).await?;
            if how.ends_with("locked") {
                for _ in 0..identity::MAX_FAILED_SIGN_INS {
                    identity::sign_in(handle, email, "a wrong one").await.ok();
                }
            }
            happens(ready, &who, raised).await?;
        }
        "raised with a given passkey" | "the passkey revoked" => {
            let grant = joined().await?;
            let me = as_them(ready, &grant.token).await?;
            let session = me.principal().session.clone().expect("a session");
            let key = register_finished(handle, &session, email.as_bytes()).await?;
            if how == "the passkey revoked" {
                identity::revoke_token(handle, &grant.token).await?;
                passkey::revoke_for_account(handle, &who.id, &key.id).await?;
            } else {
                happens(ready, &who, raised).await?;
            }
        }
        "a permission" => {
            joined().await?;
            happens(ready, &who, Change::Permission).await?;
        }
        "a delegation" => {
            given_a_password(ready, by, email).await?;
            happens(ready, &who, Change::Delegation).await?;
        }
        "closed, raised and opened again" => {
            joined().await?;
            let named = serde_json::json!({"email": email});
            ready
                .call(&ready.owner, "identity.disable", named.clone())
                .await?;
            happens(ready, &who, raised).await?;
            ready.call(&ready.owner, "identity.enable", named).await?;
        }
        "signed out" | "an owner signed out" => {
            let grant = joined().await?;
            identity::revoke_token(handle, &grant.token).await?;
        }
        "the session ran out" => {
            joined().await?;
            sql(
                ready,
                "UPDATE session SET expires_at = time::now() - 1m
                     WHERE user = type::record('app_user', $id);",
                &who.id,
            )
            .await?;
        }
        "every session ended" => {
            joined().await?;
            let named = serde_json::json!({"email": email});
            ready.call(&ready.owner, "identity.revoke", named).await?;
        }
        other => panic!("nobody lost it like this: {other}"),
    }
    Ok(who)
}

/// The presses somebody makes on the person's page until the person is in.
async fn presses_until_in(ready: &Ready, who: &Account) -> Result<Option<u32>> {
    let target = serde_json::json!({"id": who.id});
    let shown = ready
        .call(&ready.owner, "identity.person", target.clone())
        .await?;
    let (presses, code) = if shown["needsFreshCode"] == true {
        assert_eq!(
            shown["mayRenewInvitation"], true,
            "a sentence and no button"
        );
        let fresh = ready
            .call(&ready.owner, "identity.renew_invitation", target)
            .await?;
        (
            1,
            fresh["oneTimeCode"].as_str().expect("a code").to_string(),
        )
    } else if shown["asksForACode"] == true {
        assert_ne!(shown["mayRenewInvitation"], true, "a button and mail");
        (0, mailed(ready, &who.email).await?)
    } else {
        return Ok(None);
    };
    let grant = identity::sign_in_with_code(&ready.handle, &who.email, &code).await?;
    identity::authenticate(&ready.handle, &grant.token).await?;
    // In, and the page asks nothing more of anybody.
    let shown = ready
        .call(
            &ready.owner,
            "identity.person",
            serde_json::json!({"id": who.id}),
        )
        .await?;
    for flag in ["needsFreshCode", "asksForACode", "mayRenewInvitation"] {
        assert_ne!(shown[flag], true, "{flag} for somebody who is in");
    }
    Ok(Some(presses))
}

#[test]
fn nobody_is_left_outside() {
    deep(|| async {
        let ready = ready().await?;
        let mut wrong = Vec::new();
        let mut people = Vec::new();
        for (n, how) in LOST.into_iter().enumerate() {
            let who = loses_everything(&ready, how, &format!("lost-{n}@acme.com")).await?;
            let presses = presses_until_in(&ready, &who).await?;
            if presses != Some(1) {
                wrong.push(format!("{how}: {presses:?} presses without mail"));
            }
            // The same again, for when the workspace sends mail.
            people.push((
                how,
                loses_everything(&ready, how, &format!("post-{n}@acme.com")).await?,
            ));
        }
        ready
            .call(
                &ready.owner,
                "mail.set_server",
                serde_json::json!({"host": "127.0.0.1", "port": 9, "security": "none",
                    "from": "lab@acme.com"}),
            )
            .await?;
        for (how, who) in people {
            let presses = presses_until_in(&ready, &who).await?;
            if presses != Some(0) {
                wrong.push(format!("{how}: {presses:?} presses with mail"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        Ok(())
    });
}

/// The only owner, with neither password nor passkey nor mail, has nobody who
/// may show them a code. Their page says what the server's own command is
/// while they are still in, and a manager reads it once they are out.
#[tokio::test]
async fn the_only_owner_is_told_of_the_servers_own_command() -> Result<()> {
    let ready = ready().await?;
    let (second, code) = joins(&ready, &ready.owner, "alone@acme.com", Role::Owner).await?;
    let grant = identity::sign_in_with_code(&ready.handle, &second.email, &code).await?;
    let page = serde_json::json!({"id": second.id});
    let shown = ready
        .call(&ready.owner, "identity.person", page.clone())
        .await?;
    assert_ne!(shown["needsTheServer"], true, "another owner can: {shown}");
    // An owner with a password lowers themselves.
    role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await?;
    let alone = as_them(&ready, &grant.token).await?;
    let shown = ready.call(&alone, "identity.person", page.clone()).await?;
    assert_eq!(shown["needsTheServer"], true, "{shown}");
    identity::revoke_token(&ready.handle, &grant.token).await?;
    let shown = ready
        .call(&ready.manager, "identity.person", page.clone())
        .await?;
    assert_eq!(shown["needsTheServer"], true, "{shown}");
    assert_ne!(shown["needsFreshCode"], true, "a manager lets no owner in");
    // What the command prints.
    let code = mailed(&ready, &second.email).await?;
    let grant = identity::sign_in_with_code(&ready.handle, &second.email, &code).await?;
    chooses(&ready, &grant.token).await?;
    let shown = ready.call(&ready.manager, "identity.person", page).await?;
    assert_ne!(shown["needsTheServer"], true, "{shown}");
    Ok(())
}

/// A person's own second try at the same trick: a key somebody else made is no
/// proof either, and neither is a password changed twice.
#[tokio::test]
async fn a_mark_is_copied_however_often_the_password_is_changed() -> Result<()> {
    let ready = ready().await?;
    let handle = &ready.handle;
    let (twice, _) = joins(&ready, &ready.manager, "twice@acme.com", Role::Staff).await?;
    given_a_password(&ready, &ready.manager, &twice.email).await?;
    for password in [PASSWORD, OWN] {
        let grant = identity::sign_in(handle, &twice.email, password).await?;
        chooses(&ready, &grant.token).await?;
    }
    let (keyed, _) = joins(&ready, &ready.manager, "by-key@acme.com", Role::Staff).await?;
    let key = a_key(&ready.manager, &keyed.email).await?;
    chooses(&ready, &key).await?;
    for who in [&twice, &keyed] {
        identity::sign_in(handle, &who.email, OWN).await?;
        happens(&ready, who, Change::Direct(Role::Owner)).await?;
        assert!(
            identity::sign_in(handle, &who.email, OWN).await.is_err(),
            "{} opened the owner",
            who.email
        );
    }
    Ok(())
}

/// The console's accounts are `console:<number>`: the hash is after the last
/// colon.
#[tokio::test]
async fn a_password_given_by_an_id_with_a_colon_opens_the_account() -> Result<()> {
    let ready = ready().await?;
    let (who, _) = joins(&ready, &ready.manager, "helped@acme.com", Role::Staff).await?;
    let console = Ctx::system(&ready.db, &Store::in_memory(), "acme")
        .await?
        .acting_for("console", "7")?;
    given_a_password(&ready, &console, &who.email).await?;
    let grant = identity::sign_in(&ready.handle, &who.email, PASSWORD).await?;
    // And the mark is copied whole.
    chooses(&ready, &grant.token).await?;
    identity::sign_in(&ready.handle, &who.email, OWN).await?;
    happens(&ready, &who, Change::Direct(Role::Owner)).await?;
    assert!(
        identity::sign_in(&ready.handle, &who.email, OWN)
            .await
            .is_err()
    );
    Ok(())
}
