use super::*;

#[test]
fn a_password_verifies_against_its_own_hash_and_nothing_else() {
    let hash = hash_password("correct horse battery staple").expect("hashes");
    assert!(verify_password("correct horse battery staple", &hash));
    assert!(!verify_password("correct horse battery stapl", &hash));
    // Two hashes of one password differ: the salt is doing its work.
    let again = hash_password("correct horse battery staple").expect("hashes");
    assert_ne!(hash, again);
    assert!(hash.starts_with("$argon2id$"), "{hash}");
}

#[test]
fn a_token_is_never_stored_as_itself() {
    let token = random_token();
    assert_eq!(token.len(), 64);
    assert_ne!(digest(&token), token);
    assert_eq!(digest(&token).len(), 64);
    assert_eq!(digest(&token), digest(&token), "the digest is stable");
    assert_ne!(random_token(), random_token());
}

#[test]
fn a_code_is_six_digits_and_moves() {
    let codes: Vec<String> = (0..20).map(|_| six_digits()).collect();
    for code in &codes {
        assert_eq!(code.len(), 6, "{code}");
        assert!(code.chars().all(|c| c.is_ascii_digit()), "{code}");
    }
    assert!(
        codes.iter().collect::<std::collections::HashSet<_>>().len() > 1,
        "twenty codes in a row cannot all be the same"
    );
}

#[test]
fn a_role_that_is_not_a_role_is_refused() {
    assert_eq!("owner".parse::<Role>().expect("a role"), Role::Owner);
    let err = "admin".parse::<Role>().expect_err("not a role");
    assert_eq!(err.code, "identity.unknown_role");
}

#[test]
fn the_machine_is_not_a_person() {
    let system = Principal::system();
    assert!(system.is_system());
    assert!(system.session.is_none());
    assert!(!system.is_person());
    // The operator at the server's own command line is not a person at a
    // keyboard either, but the person-only check lets it through: it holds
    // the machine's authority and has no session to prove itself on.
    let operator = Principal::operator();
    assert!(operator.is_operator());
    assert!(!operator.is_person());
    assert!(operator.session.is_none());
    // Every other kind the platform makes is refused an act that asks a
    // person: only a person, or the command line's operator, can answer
    // the question (security review 2026-11-27, finding 3).
    for kind in [
        "system",
        "public",
        "scheduled",
        "automation",
        "script",
        "guest",
        "agent",
        "stream",
        "portal",
        "app_user",
        "key:Deploy",
    ] {
        let principal = Principal {
            kind: kind.into(),
            ..Principal::system()
        };
        assert!(!principal.is_person(), "{kind}");
    }
    assert!(
        Principal {
            kind: "person".into(),
            ..Principal::system()
        }
        .is_person()
    );
}

#[tokio::test]
async fn the_company_row_of_one_person_is_written_by_many_at_once() -> Result<()> {
    // The shell opens the describe, the bell and presence together, and
    // each writes this person's `company_actor` row. Two writers used to
    // collide, and the request that lost was answered "no session": the
    // browser signed the person straight back out.
    let db = crate::db::Db::in_memory().await?;
    let handle = db.tenant(&crate::db::TenantId::parse("acme")?).await?;
    migrate(&handle).await?;
    let user = create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let companies = vec![DEFAULT_COMPANY.to_string()];
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let handle = handle.clone();
        let user = user.id.clone();
        let companies = companies.clone();
        tasks.push(tokio::spawn(async move {
            sync_company_actor(&handle, &user, &companies).await
        }));
    }
    for task in tasks {
        task.await.expect("the write runs")?;
    }
    Ok(())
}

/// A workspace with an owner, a manager and somebody on the staff.
async fn three_people() -> Result<(crate::db::Db, Handle, [User; 3])> {
    let db = crate::db::Db::in_memory().await?;
    let handle = db.tenant(&crate::db::TenantId::parse("acme")?).await?;
    migrate(&handle).await?;
    let mut people = Vec::new();
    for role in [Role::Owner, Role::Manager, Role::Staff] {
        people.push(
            create_user(
                &handle,
                NewUser {
                    email: format!("{role}@example.com"),
                    name: role.to_string(),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?,
        );
    }
    let people = people.try_into().expect("three people");
    Ok((db, handle, people))
}

/// What the caller was allowed on is asked again where the password is
/// written: the account given more, or the one who sets it given less, since.
#[tokio::test]
async fn a_password_is_not_stored_for_what_has_changed_since_it_was_allowed() -> Result<()> {
    let (_db, handle, [owner, manager, staff]) = three_people().await?;
    let lent = Delegation {
        owner: owner.id.clone(),
        until: None,
    };
    let by = |user: &User| Principal::of_account(user, Utc::now());
    let next = "another long password";

    give_password(&handle, &staff, next, &by(&manager)?).await?;
    let staff = get_by_id(&handle, &staff.id).await?;
    let more = add_permission(&handle, &staff.id, vec!["partners.write".into()]).await?;
    let late = give_password(&handle, &staff, next, &by(&manager)?).await;
    assert_eq!(late.expect_err("a permission").code, "action.not_allowed");
    give_password(&handle, &more, next, &by(&owner)?).await?;

    let held = store_delegation(&handle, &manager.id, Some(lent)).await?;
    let late = give_password(&handle, &manager, next, &by(&owner)?).await;
    assert_eq!(late.expect_err("a delegation").code, "action.not_allowed");
    store_delegation(&handle, &manager.id, None).await?;
    let late = give_password(&handle, &more, next, &by(&held)?).await;
    assert_eq!(late.expect_err("taken back").code, "action.not_allowed");
    set_role(&handle, &manager.email, Role::Staff).await?;
    let late = give_password(&handle, &more, next, &by(&manager)?).await;
    assert_eq!(late.expect_err("lowered").code, "action.not_allowed");
    Ok(())
}

/// The first step was right for the account as it was read then.
#[tokio::test]
async fn a_sign_in_let_through_before_the_account_was_given_more_opens_nothing() -> Result<()> {
    let (_db, handle, [owner, manager, staff]) = three_people().await?;
    add_permission(&handle, &staff.id, vec!["partners.write".into()]).await?;
    let lent = Delegation {
        owner: owner.id,
        until: None,
    };
    store_delegation(&handle, &manager.id, Some(lent)).await?;
    for before in [staff, manager] {
        let late = opening::open_one_step(&handle, &before, None).await;
        assert_eq!(
            late.map(|_| ()).expect_err("let through before").code,
            "identity.bad_credentials"
        );
        let now = get_by_id(&handle, &before.id).await?;
        opening::open_one_step(&handle, &now, None).await?;
    }
    Ok(())
}

/// Nor does a password somebody gave open anything once it has ended, however
/// late that came between its being compared and the session.
#[tokio::test]
async fn a_given_password_that_ended_during_the_sign_in_opens_nothing() -> Result<()> {
    let (_db, handle, [_, manager, staff]) = three_people().await?;
    let by = Principal::of_account(&manager, Utc::now())?;
    give_password(&handle, &staff, "another long password", &by).await?;
    let staff = get_by_id(&handle, &staff.id).await?;
    let (text, hash) = password_of(&handle, &staff.id).await?.expect("a password");
    let mark = Mark {
        text: text.expect("a mark"),
        password: Some(hash),
    };
    opening::open_one_step(&handle, &staff, Some(&mark)).await?;
    handle
        .conn()
        .query("UPDATE type::record('app_user', $id) SET password_hash = NONE")
        .bind(("id", staff.id.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let late = opening::open_one_step(&handle, &staff, Some(&mark)).await;
    assert_eq!(
        late.map(|_| ()).expect_err("ended meanwhile").code,
        "identity.bad_credentials"
    );
    Ok(())
}

/// The second step does not take the first one's mark away.
#[tokio::test]
async fn a_session_keeps_the_mark_of_the_sign_in_that_waited_for_it() -> Result<()> {
    let (_db, handle, [_, _, staff]) = three_people().await?;
    let text = users::mark_of_who_saw("console:7");
    let mark = Mark {
        text: text.clone(),
        password: None,
    };
    let (token, _) = open_waiting(&handle, &staff, Duration::minutes(5), Some(&mark)).await?;
    let mut waiting = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM session WHERE token_hash = $hash")
        .bind(("hash", digest(&token)))
        .await
        .map_err(AppError::from)?;
    let waiting: Option<String> = waiting.take(0).map_err(AppError::from)?;
    Opening::person(&handle, &staff, true)?
        .bind(handle.guarded(OPEN_SESSION))
        .bind("user", &staff.id)
        .bind("waiting", waiting)
        .run()
        .await?;
    let mut opened = handle
        .conn()
        .query("SELECT VALUE opened_by FROM session WHERE kind = 'person'")
        .await
        .map_err(AppError::from)?;
    let opened: Vec<Option<String>> = opened.take(0).map_err(AppError::from)?;
    assert_eq!(opened, [Some(text)]);
    Ok(())
}

/// An owner's leaving is written once for the whole workspace: no statement of
/// it runs again for each person, or two thousand people take minutes.
#[test]
fn an_owner_leaves_in_as_many_statements_however_many_people_there_are() {
    let text = crate::surql::code_only(end_what_a_former_owner_holds!());
    let count = |word: &str| text.split_whitespace().filter(|one| *one == word).count();
    assert_eq!(count("FOR"), 0, "a statement for each person: {text}");
    let writes = count("(UPDATE") + count("UPDATE") + count("(DELETE") + count("DELETE");
    assert_eq!(writes, 14, "{text}");
}
