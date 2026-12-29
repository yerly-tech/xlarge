//! An owner who hands over: what still depends on them ends, and what somebody
//! else has made their own stays.

use super::*;

/// What one owner lets another in with, and what they then made.
struct Heir {
    who: Account,
    key: String,
    program: Program,
}

/// Somebody the founder showed a code, who chose a password after it and set
/// up everything else in a session that password opened.
async fn an_heir(ready: &Ready, registry: &Registry, email: &str) -> Result<Heir> {
    let (who, code) = joins(ready, &ready.owner, email, Role::Owner).await?;
    let grant = identity::sign_in_with_code(&ready.handle, email, &code).await?;
    chooses(ready, &grant.token).await?;
    let there = session_of(ready, email, OWN).await?;
    let sid = there.principal().session.clone().expect("a session");
    register_finished(&ready.handle, &sid, email.as_bytes()).await?;
    Ok(Heir {
        key: a_key(&there, email).await?,
        program: agrees(ready, registry, &there).await?,
        who,
    })
}

async fn roles_offered(ready: &Ready) -> Result<usize> {
    let mine = ready.owner.principal().user.clone();
    let shown = page(ready, &ready.owner, &mine).await?;
    Ok(shown["roles"].as_array().map_or(0, Vec::len))
}

/// No mail, no operator, one step: as the pages say it.
#[test]
fn a_workspace_without_mail_is_handed_over_in_one_step() {
    deep(|| async {
        for erased in [false, true] {
            let ready = ready().await?;
            let (heir, code) = joins(&ready, &ready.owner, "heir@acme.com", Role::Owner).await?;
            assert_eq!(roles_offered(&ready).await?, 1, "nobody else is in yet");
            let grant = identity::sign_in_with_code(&ready.handle, &heir.email, &code).await?;
            chooses(&ready, &grant.token).await?;
            assert_eq!(roles_offered(&ready).await?, 5);
            if erased {
                let mine = ready.owner.principal().user.clone();
                identity::delete_account(&ready.handle, &mine).await?;
            } else {
                role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await?;
            }
            let there = session_of(&ready, &heir.email, OWN).await?;
            assert_eq!(there.role(), Role::Owner);
        }
        Ok(())
    });
}

/// Whoever lowers or closes an owner is the one acting: what lets them in
/// stays, whoever gave it.
#[test]
fn whoever_lowers_an_owner_keeps_their_own_ways_in() {
    deep(|| async {
        for closed in [false, true] {
            let ready = ready().await?;
            let handle = &ready.handle;
            let (heir, _) = joins(&ready, &ready.owner, "heir@acme.com", Role::Owner).await?;
            given_a_password(&ready, &ready.owner, &heir.email).await?;
            let token = identity::sign_in(handle, &heir.email, PASSWORD)
                .await?
                .token;
            let there = as_them(&ready, &token).await?;
            if closed {
                let named = json!({"email": "owner@acme.com"});
                ready.call(&there, "identity.disable", named).await?;
            } else {
                role_becomes(&ready, &there, "owner@acme.com", "staff").await?;
            }
            assert!(opens(&ready, &token).await);
            identity::sign_in(handle, &heir.email, PASSWORD).await?;
        }
        Ok(())
    });
}

/// By themselves an owner takes along what they gave and nobody has used, and
/// a password they still know. What somebody chose or made since stays, and so
/// does what that person gave others.
#[test]
fn an_owner_who_steps_down_takes_only_what_still_depends_on_them() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let registry = with_connectors(&ready).await?;
        let heir = an_heir(&ready, &registry, "heir@acme.com").await?;
        let by_heir = session_of(&ready, &heir.who.email, OWN).await?;
        let (helped, _) = joins(&ready, &by_heir, "helped@acme.com", Role::Manager).await?;
        given_a_password(&ready, &by_heir, &helped.email).await?;
        let made_by_heir = a_key(&by_heir, &helped.email).await?;
        // What still depends on the founder.
        let (waits, unused) = joins(&ready, &ready.owner, "waits@acme.com", Role::Owner).await?;
        let (given, _) = joins(&ready, &ready.owner, "given@acme.com", Role::Manager).await?;
        given_a_password(&ready, &ready.owner, &given.email).await?;
        let made = a_key(&ready.owner, &helped.email).await?;

        role_becomes(&ready, &ready.owner, "owner@acme.com", "staff").await?;

        identity::sign_in(handle, &heir.who.email, OWN).await?;
        authenticate_with(handle, heir.who.email.as_bytes(), 0).await?;
        assert!(opens(&ready, &heir.key).await, "their own key");
        assert_eq!(next_role(&ready, &heir.program).await?, Role::Owner);
        identity::sign_in(handle, &helped.email, PASSWORD).await?;
        assert!(opens(&ready, &made_by_heir).await, "the heir's key");

        let late = identity::sign_in_with_code(handle, &waits.email, &unused).await;
        assert!(late.is_err(), "a code nobody had used");
        let late = identity::sign_in(handle, &given.email, PASSWORD).await;
        assert!(late.is_err(), "a password the founder knows");
        assert!(!opens(&ready, &made).await, "a key the founder made");
        Ok(())
    });
}

/// Sent away by another owner, they take along everything that carries their
/// mark, a password chosen where they could have been signed in too.
#[test]
fn an_owner_who_is_lowered_by_another_takes_their_marks_along() {
    deep(|| async {
        let ready = ready().await?;
        let registry = with_connectors(&ready).await?;
        let heir = an_heir(&ready, &registry, "heir@acme.com").await?;
        let third = on_their_own(&ready, "third@acme.com", Role::Owner).await?;
        let by_third = session_of(&ready, &third.email, OWN).await?;
        role_becomes(&ready, &by_third, "owner@acme.com", "staff").await?;
        let email = &heir.who.email;
        assert!(identity::sign_in(&ready.handle, email, OWN).await.is_err());
        let passkey = authenticate_with(&ready.handle, email.as_bytes(), 0).await;
        assert!(passkey.is_err());
        assert!(!opens(&ready, &heir.key).await);
        assert!(next_role(&ready, &heir.program).await.is_err());
        let shown = page(&ready, &by_third, &heir.who.id).await?;
        assert_eq!(shown["needsFreshCode"], true, "{shown}");
        identity::sign_in(&ready.handle, &third.email, OWN).await?;
        Ok(())
    });
}

/// One owner gave another a password and signed in with it. What was given
/// there ends with the first, whoever's name it was given in.
#[test]
fn what_is_given_in_a_session_carries_the_sessions_own_mark() {
    deep(|| async {
        for by_themselves in [false, true] {
            let ready = ready().await?;
            let handle = &ready.handle;
            let first = on_their_own(&ready, "first@acme.com", Role::Owner).await?;
            let by_first = session_of(&ready, &first.email, OWN).await?;
            let (second, _) = joins(&ready, &by_first, "second@acme.com", Role::Owner).await?;
            given_a_password(&ready, &by_first, &second.email).await?;
            let by_second = session_of(&ready, &second.email, PASSWORD).await?;
            let (owner, _) = joins(&ready, &by_second, "third@acme.com", Role::Owner).await?;
            let (lent, _) = joins(&ready, &by_second, "lent@acme.com", Role::Manager).await?;
            for who in [&owner, &lent] {
                given_a_password(&ready, &by_second, &who.email).await?;
            }
            happens(&ready, &lent, Change::Delegation).await?;
            let (waits, code) = joins(&ready, &by_second, "fourth@acme.com", Role::Owner).await?;
            let staff = on_their_own(&ready, "staff@acme.com", Role::Staff).await?;
            let key = a_key(&by_second, &staff.email).await?;
            assert!(opens(&ready, &key).await);

            let by = if by_themselves {
                &by_first
            } else {
                &ready.owner
            };
            role_becomes(&ready, by, &first.email, "staff").await?;

            for who in [&second, &owner, &lent] {
                let still = identity::sign_in(handle, &who.email, PASSWORD).await;
                assert!(still.is_err(), "the password of {}", who.email);
            }
            let still = identity::sign_in_with_code(handle, &waits.email, &code).await;
            assert!(still.is_err(), "the code");
            assert!(!opens(&ready, &key).await, "the key");
        }
        Ok(())
    });
}

/// A session somebody else could have had is long over: what was left running
/// since is the person's own, a rule as a report.
#[test]
fn a_rule_made_after_the_marked_session_goes_on() {
    deep(|| async {
        let ready = ready().await?;
        let handle = &ready.handle;
        let (who, code) = joins(&ready, &ready.manager, "long@acme.com", Role::Operator).await?;
        identity::sign_in_with_code(handle, &who.email, &code).await?;
        sql(
            &ready,
            "UPDATE session SET revoked_at = time::now() - 300d, expires_at = time::now() - 270d
                 WHERE user = type::record('app_user', $id);",
            &who.id,
        )
        .await?;
        leaves_running(&ready, &who.id).await?;
        happens(&ready, &who, RAISED).await?;
        assert_eq!(
            still_running(&ready, &who.id).await?,
            json!({"told": true, "sent": true, "ruled": true})
        );
        Ok(())
    });
}
