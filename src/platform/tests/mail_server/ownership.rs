//! Concurrent changes of ownership and the authority that ends with them.

use super::*;
use xlarge_platform::delegation::{self, Lending};

fn loan(ctx: &Ctx) -> Lending {
    Lending {
        delegate: "manager@acme.com".into(),
        starts_on: ctx.today().to_string(),
        ends_on: "2099-01-01".into(),
        reason: "On leave".into(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn approval_delegation_in_a_marked_session_ends_even_during_promotion() -> Result<()> {
    let ready = ready().await?;
    let mut running = 0;
    for n in 0..12 {
        let email = format!("lender-{n}@acme.com");
        let (who, _) = joins(&ready, &ready.manager, &email, Role::Staff).await?;
        given_a_password(&ready, &ready.manager, &email).await?;
        let there = session_of(&ready, &email, PASSWORD).await?;
        let (lent, raised) = tokio::join!(
            delegation::lend(&there, loan(&there)),
            happens(&ready, &who, RAISED)
        );
        raised?;
        match lent {
            Ok(row) => {
                running += usize::from(delegation::get(&ready.handle, &row.id).await?.running)
            }
            Err(err) => assert_eq!(err.code, "identity.no_session"),
        }
    }
    assert_eq!(running, 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn two_owners_lowering_one_another_leave_one_owner() -> Result<()> {
    let ready = ready().await?;
    let other = on_their_own(&ready, "other@acme.com", Role::Owner).await?;
    let there = session_of(&ready, &other.email, OWN).await?;
    let (one, two) = tokio::join!(
        role_becomes(&ready, &there, "owner@acme.com", "staff"),
        role_becomes(&ready, &ready.owner, &other.email, "staff"),
    );
    one_owner_stays(&ready, one, two).await
}

async fn one_owner_stays(ready: &Ready, a: Result<()>, b: Result<()>) -> Result<()> {
    let err = match (a, b) {
        (Ok(()), Err(err)) | (Err(err), Ok(())) => err,
        pair => panic!("exactly one departure must succeed: {pair:?}"),
    };
    assert_eq!(err.code, "identity.last_owner");
    let count: Option<i64> = ready
        .handle
        .guarded("RETURN count(SELECT id FROM app_user WHERE role = 'owner' AND state = 'active');")
        .run()
        .await?
        .answer()?;
    assert_eq!(count, Some(1));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn the_last_owner_stays_even_when_both_departures_are_written_directly() -> Result<()> {
    let ready = ready().await?;
    let other = on_their_own(&ready, "other@acme.com", Role::Owner).await?;
    let first = "owner@acme.com";
    let lower = "UPDATE type::record('app_user', $id) SET role = 'staff', version += 1;";
    for _ in 0..12 {
        let (one, two) = tokio::join!(
            sql(&ready, lower, &ready.owner.principal().user),
            sql(&ready, lower, &other.id)
        );
        one_owner_stays(&ready, one, two).await?;
        sql(
            &ready,
            "UPDATE app_user SET role = 'owner', version += 1 WHERE role = 'staff';",
            "",
        )
        .await?;

        let (one, two) = tokio::join!(
            identity::set_role(&ready.handle, first, Role::Staff),
            identity::set_role(&ready.handle, &other.email, Role::Staff)
        );
        one_owner_stays(&ready, one.map(drop), two.map(drop)).await?;
        sql(
            &ready,
            "UPDATE app_user SET role = 'owner', version += 1 WHERE role = 'staff';",
            "",
        )
        .await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn closing_and_erasing_owners_together_leaves_one_owner() -> Result<()> {
    let ready = ready().await?;
    let other = on_their_own(&ready, "other@acme.com", Role::Owner).await?;
    let (one, two) = tokio::join!(
        identity::set_state(
            &ready.handle,
            "owner@acme.com",
            identity::UserState::Disabled
        ),
        identity::delete_account(&ready.handle, &other.id),
    );
    one_owner_stays(&ready, one.map(drop), two).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn credentials_given_during_a_change_of_owner_end_with_the_givers_session() -> Result<()> {
    let ready = ready().await?;
    let h = &ready.handle;
    for n in 0..3 {
        let owner = on_their_own(&ready, &format!("owner-{n}@acme.com"), Role::Owner).await?;
        let by = session_of(&ready, &owner.email, OWN).await?;
        let (manager, _) =
            joins(&ready, &by, &format!("manager-{n}@acme.com"), Role::Manager).await?;
        happens(&ready, &manager, Change::Delegation).await?;
        let (invited, _) =
            joins(&ready, &by, &format!("invited-{n}@acme.com"), Role::Owner).await?;
        let (staff, _) = joins(&ready, &by, &format!("staff-{n}@acme.com"), Role::Staff).await?;
        let (password, code, key, lowered) = tokio::join!(
            given_a_password(&ready, &by, &manager.email),
            ready.call(&by, "identity.renew_invitation", json!({"id": invited.id})),
            a_key(&by, &staff.email),
            leaves(&ready, &owner, Leaves::Lowered),
        );
        lowered?;
        if password.is_ok() {
            assert!(
                identity::sign_in(h, &manager.email, PASSWORD)
                    .await
                    .is_err()
            );
        }
        if let Ok(shown) = code {
            let value = shown["oneTimeCode"].as_str().expect("a shown code");
            assert!(
                identity::sign_in_with_code(h, &invited.email, value)
                    .await
                    .is_err()
            );
        }
        if let Ok(secret) = key {
            assert!(!opens(&ready, &secret).await);
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn two_owners_can_give_keys_to_different_people_at_once() -> Result<()> {
    let ready = ready().await?;
    let other = on_their_own(&ready, "other@acme.com", Role::Owner).await?;
    let there = session_of(&ready, &other.email, OWN).await?;
    let (first, _) = joins(&ready, &ready.owner, "first@acme.com", Role::Staff).await?;
    let (second, _) = joins(&ready, &there, "second@acme.com", Role::Staff).await?;
    let (one, two) = tokio::try_join!(
        a_key(&ready.owner, &first.email),
        a_key(&there, &second.email)
    )?;
    assert!(opens(&ready, &one).await && opens(&ready, &two).await);
    Ok(())
}
