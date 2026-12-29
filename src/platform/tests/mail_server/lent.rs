//! Approval authority a leave lends beside the same lent by hand: what ends it,
//! what does not, and what happens at the very moment of a change of role.

use xlarge_platform::delegation::{self, Delegation, LeaveAsked, LeaveLending, Lending};
use xlarge_platform::ids;

use super::*;

/// A leave asked for by whoever is there, naming the manager. Answers its id.
async fn asks(ready: &Ready, there: &Ctx) -> Result<String> {
    let leave = ids::new_id();
    delegation::ask_for_leave(
        there,
        LeaveAsked {
            leave: &leave,
            delegate: Some(&ready.manager.principal().user),
            update: "",
            binds: Vec::new(),
        },
    )
    .await?;
    Ok(leave)
}

/// That leave, approved now. With `end` it is the same leave made shorter.
async fn approved(
    ready: &Ready,
    lender: &Account,
    leave: &str,
    end: Option<&str>,
) -> Result<Delegation> {
    let today = ready.manager.today().date;
    let to = today + TimeDelta::days(if end.is_some() { 5 } else { 9 });
    let lent = delegation::lend_for_leave(
        &ready.manager,
        LeaveLending {
            lender: &lender.id,
            leave,
            delegate: Some(&ready.manager.principal().user),
            from: today,
            to,
            half_first: false,
            half_last: false,
            end,
            ended_by: &lender.id,
            update: "",
            binds: Vec::new(),
        },
    )
    .await?;
    Ok(lent.expect("the delegate is here"))
}

async fn by_hand(there: &Ctx) -> Result<Delegation> {
    delegation::lend(
        there,
        Lending {
            delegate: "manager@acme.com".into(),
            starts_on: there.today().to_string(),
            ends_on: "2099-01-01".into(),
            reason: "On leave".into(),
        },
    )
    .await
}

async fn runs(ready: &Ready, lent: &Delegation) -> Result<bool> {
    Ok(delegation::get(&ready.handle, &lent.id).await?.running)
}

/// Somebody signed in with the code `by` was shown for them.
async fn shown_in(ready: &Ready, by: &Ctx, email: &str, role: Role) -> Result<(Account, String)> {
    let (who, code) = joins(ready, by, email, role).await?;
    let grant = identity::sign_in_with_code(&ready.handle, email, &code).await?;
    Ok((who, grant.token))
}

/// A session of the person's own, opened by a code mailed to them.
async fn in_ones_own(ready: &Ready, who: &Account) -> Result<Ctx> {
    let code = mailed(ready, &who.email).await?;
    let own = identity::sign_in_with_code(&ready.handle, &who.email, &code).await?;
    as_them(ready, &own.token).await
}

/// No role is given and nothing is taken: the person signs out, chooses a
/// password of their own through their mail, or is lowered. By hand it stays,
/// as the document's table says, and so it does with a leave.
#[tokio::test]
async fn a_leave_lends_until_a_role_is_given() -> Result<()> {
    let ready = ready().await?;
    let mut wrong = Vec::new();
    for (n, how) in ["signed out", "a password by mail", "lowered"]
        .into_iter()
        .enumerate()
    {
        let email = format!("leaver-{n}@acme.com");
        let (who, token) = shown_in(&ready, &ready.manager, &email, Role::Operator).await?;
        let there = as_them(&ready, &token).await?;
        let hand = by_hand(&there).await?;
        let asked = asks(&ready, &there).await?;
        match how {
            "signed out" => identity::revoke_token(&ready.handle, &token).await?,
            "lowered" => happens(&ready, &who, Change::Direct(Role::Staff)).await?,
            _ => {
                let code = mailed(&ready, &email).await?;
                let own = identity::sign_in_with_code(&ready.handle, &email, &code).await?;
                chooses(&ready, &own.token).await?;
            }
        }
        let leave = approved(&ready, &who, &asked, None).await?;
        let (hand, leave) = (runs(&ready, &hand).await?, runs(&ready, &leave).await?);
        println!("{how}: by hand {hand}, by a leave {leave}");
        if !(hand && leave) {
            wrong.push(format!("{how}: by hand {hand}, by a leave {leave}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A higher role ends what was lent where an owner's code had let the person
/// in, and what a manager's key asked for. The code the same owner
/// shows after it opens the account again, and brings back neither.
#[tokio::test]
async fn a_fresh_code_does_not_bring_back_what_a_leave_lent() -> Result<()> {
    let ready = ready().await?;
    let mut wrong = Vec::new();
    for with_a_managers_key in [false, true] {
        let email = format!("raised-{with_a_managers_key}@acme.com");
        let (who, token) = shown_in(&ready, &ready.owner, &email, Role::Operator).await?;
        let there = as_them(&ready, &token).await?;
        let hand = by_hand(&there).await?;
        let asked = if with_a_managers_key {
            let key = a_key(&ready.manager, &email).await?;
            asks(&ready, &as_them(&ready, &key).await?).await?
        } else {
            asks(&ready, &there).await?
        };
        happens(&ready, &who, RAISED).await?;
        let fresh = ready
            .call(
                &ready.owner,
                "identity.renew_invitation",
                json!({"id": who.id}),
            )
            .await?;
        let code = fresh["oneTimeCode"].as_str().expect("a code");
        identity::sign_in_with_code(&ready.handle, &email, code).await?;
        let leave = approved(&ready, &who, &asked, None).await?;
        let (hand, leave) = (runs(&ready, &hand).await?, runs(&ready, &leave).await?);
        println!("a manager's key {with_a_managers_key}: by hand {hand}, by a leave {leave}");
        if hand || leave {
            wrong.push(format!(
                "a manager's key {with_a_managers_key}: by hand {hand}, by a leave {leave}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// Asked for in a session of the person's own, while an older one that a
/// manager's code opened was still good.
#[tokio::test]
async fn a_leave_asked_in_ones_own_session_stays_beside_a_marked_one() -> Result<()> {
    let ready = ready().await?;
    let (who, _) = shown_in(&ready, &ready.manager, "both@acme.com", Role::Operator).await?;
    let own = in_ones_own(&ready, &who).await?;
    let hand = by_hand(&own).await?;
    let asked = asks(&ready, &own).await?;
    let leave = approved(&ready, &who, &asked, None).await?;
    happens(&ready, &who, RAISED).await?;
    let (hand, leave) = (runs(&ready, &hand).await?, runs(&ready, &leave).await?);
    println!("own beside a marked one: by hand {hand}, by a leave {leave}");
    assert!(hand && leave, "by hand {hand}, by a leave {leave}");
    Ok(())
}

/// Asked with a key somebody else made, an owner or not, it is lent as that key
/// says and ends as the document's table says of what carries their mark. A
/// session or a key that was only there is nobody's who asked. Approved before
/// the higher role or after it, it comes to the same.
#[tokio::test]
async fn a_leave_asked_with_a_key_or_beside_one() -> Result<()> {
    let ready = ready().await?;
    let mut wrong = Vec::new();
    let cases = [
        ("with a manager's key", false),
        ("with an owner's key", false),
        ("beside a manager's key", true),
        ("after a marked session was over", true),
    ];
    for (n, (how, stays)) in cases.into_iter().enumerate() {
        for late in [false, true] {
            let email = format!("asks-{n}-{late}@acme.com");
            let (who, code) = joins(&ready, &ready.manager, &email, Role::Operator).await?;
            let there = match how {
                "with a manager's key" => {
                    as_them(&ready, &a_key(&ready.manager, &email).await?).await?
                }
                "with an owner's key" => {
                    as_them(&ready, &a_key(&ready.owner, &email).await?).await?
                }
                "beside a manager's key" => {
                    a_key(&ready.manager, &email).await?;
                    in_ones_own(&ready, &who).await?
                }
                _ => {
                    let grant = identity::sign_in_with_code(&ready.handle, &email, &code).await?;
                    identity::revoke_token(&ready.handle, &grant.token).await?;
                    in_ones_own(&ready, &who).await?
                }
            };
            let asked = asks(&ready, &there).await?;
            let leave = if late {
                happens(&ready, &who, RAISED).await?;
                approved(&ready, &who, &asked, None).await?
            } else {
                let leave = approved(&ready, &who, &asked, None).await?;
                assert!(runs(&ready, &leave).await?, "{how}: until the role");
                happens(&ready, &who, RAISED).await?;
                leave
            };
            let runs = runs(&ready, &leave).await?;
            println!("{how}, late {late}: {runs}");
            if runs != stays {
                wrong.push(format!("{how}, approved late {late}: runs {runs}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A leave is not asked for in a session that has ended.
#[tokio::test]
async fn an_ended_session_asks_for_no_leave() -> Result<()> {
    let ready = ready().await?;
    let (_, token) = shown_in(&ready, &ready.manager, "ended@acme.com", Role::Operator).await?;
    let there = as_them(&ready, &token).await?;
    identity::revoke_token(&ready.handle, &token).await?;
    let refused = asks(&ready, &there).await.expect_err("the session ended");
    assert_eq!(refused.code, "identity.no_session");
    Ok(())
}

/// The owner whose code let the person in is one no more: what waits ends with
/// what was lent by hand, and an approval after it lends nothing.
#[tokio::test]
async fn a_leave_that_waits_ends_with_the_owner_whose_code_it_was() -> Result<()> {
    let ready = ready().await?;
    let second = "second@acme.com";
    let (_, token) = shown_in(&ready, &ready.owner, second, Role::Owner).await?;
    let by = as_them(&ready, &token).await?;
    let (who, token) = shown_in(&ready, &by, "helped@acme.com", Role::Operator).await?;
    let there = as_them(&ready, &token).await?;
    let hand = by_hand(&there).await?;
    let asked = asks(&ready, &there).await?;
    role_becomes(&ready, &ready.owner, second, "staff").await?;
    let leave = approved(&ready, &who, &asked, None).await?;
    let (hand, leave) = (runs(&ready, &hand).await?, runs(&ready, &leave).await?);
    assert!(!hand && !leave, "by hand {hand}, by a leave {leave}");
    Ok(())
}

/// The approval, or the shorter leave, and the higher role at one moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leave_approved_or_shortened_during_a_promotion_lends_nothing_after_it() -> Result<()> {
    let ready = ready().await?;
    let mut running = [0, 0];
    for n in 0..60 {
        let shorter = n % 2 == 1;
        let email = format!("racer-{n}@acme.com");
        let (who, token) = shown_in(&ready, &ready.manager, &email, Role::Operator).await?;
        let asked = asks(&ready, &as_them(&ready, &token).await?).await?;
        let first = if shorter {
            Some(approved(&ready, &who, &asked, None).await?.id)
        } else {
            None
        };
        let (lent, raised) = tokio::join!(
            approved(&ready, &who, &asked, first.as_deref()),
            happens(&ready, &who, RAISED)
        );
        raised?;
        running[usize::from(shorter)] += usize::from(runs(&ready, &lent?).await?);
    }
    println!("running after the promotion: {running:?}");
    assert_eq!(running, [0, 0]);
    Ok(())
}

/// The ask and the higher role at one moment: the ask is refused with the
/// session, or what it kept has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leave_asked_during_a_promotion_lends_nothing_after_it() -> Result<()> {
    let ready = ready().await?;
    let mut refused = 0;
    for n in 0..30 {
        let email = format!("asker-{n}@acme.com");
        let (who, token) = shown_in(&ready, &ready.manager, &email, Role::Operator).await?;
        let there = as_them(&ready, &token).await?;
        let (asked, raised) = tokio::join!(asks(&ready, &there), happens(&ready, &who, RAISED));
        raised?;
        match asked {
            Ok(asked) => {
                let leave = approved(&ready, &who, &asked, None).await?;
                assert!(!runs(&ready, &leave).await?, "round {n}");
            }
            Err(err) => {
                assert_eq!(err.code, "identity.no_session", "round {n}");
                refused += 1;
            }
        }
    }
    println!("refused with the session: {refused} of 30");
    Ok(())
}
