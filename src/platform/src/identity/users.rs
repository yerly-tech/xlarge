use super::*;

const PEOPLE_IN_COMPANIES: &str =
    "id IN (SELECT VALUE user FROM company_member WHERE record::id(company) IN $xl_companies)";

pub(crate) async fn people_scope(handle: &Handle) -> Result<Option<Vec<String>>> {
    let scope = handle.company_scope();
    if !scope.restricted || companies(handle).await?.len() == 1 {
        return Ok(None);
    }
    Ok(Some(scope.companies))
}

/// The same wall for a link from one record as for the people list.
pub async fn shares_company(handle: &Handle, user: &str) -> Result<bool> {
    let Some(allowed) = people_scope(handle).await? else {
        return Ok(true);
    };
    Ok(companies_of(handle, user)
        .await?
        .iter()
        .any(|id| allowed.contains(id)))
}

/// Everyone sharing an allowed company, by e-mail. Accounts themselves stay
/// workspace-owned; only this listing is narrowed (spec 199).
pub async fn list_users(handle: &Handle) -> Result<Vec<User>> {
    let companies = people_scope(handle).await?;
    let mut response =
        match companies {
            Some(companies) => {
                handle
                    .conn()
                    .query(format!(
                        "SELECT {USER_FIELDS} FROM app_user
                     WHERE state != 'deleted' AND {PEOPLE_IN_COMPANIES} ORDER BY email ASC"
                    ))
                    .bind(("xl_companies", companies))
                    .await
            }
            None => handle
                .conn()
                .query(format!(
                    "SELECT {USER_FIELDS} FROM app_user WHERE state != 'deleted' ORDER BY email ASC"
                ))
                .await,
        }
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A page of the people sharing an allowed company, in the order they joined.
pub async fn list_users_page(handle: &Handle, page: &Page) -> Result<Listing<User>> {
    people_page(handle, page, false, None).await
}

/// A work picker keeps the same company, search and cursor rules as the
/// people list. Only the choices change, never a stored reference.
pub async fn people_for_work(handle: &Handle, page: &Page) -> Result<Listing<User>> {
    people_page(handle, page, true, None).await
}

pub(crate) async fn people_page(
    handle: &Handle,
    page: &Page,
    work: bool,
    except: Option<&str>,
) -> Result<Listing<User>> {
    let mut filter = Vec::new();
    let mut binds = page.query_binds();
    if work {
        filter.push("state IN ['invited', 'active']");
        // A workspace without staff cards can still assign work to accounts.
        if let Some(left) = crate::lookup::ask::<Vec<String>>(
            handle,
            "employees.departed_accounts",
            serde_json::Value::Null,
        )
        .await?
            && !left.is_empty()
        {
            filter.push("record::id(id) NOT IN $left");
            binds.push(("left", serde_json::Value::from(left)));
        }
    } else {
        filter.push("state != 'deleted'");
    }
    if let Some(user) = except {
        filter.push("id != type::record('app_user', $except)");
        binds.push(("except", serde_json::Value::from(user)));
    }
    if page.searched().is_some() {
        filter.push(
            "fn::fold_key(email) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(name) CONTAINS fn::fold_key($query)",
        );
    }
    if let Some(companies) = people_scope(handle).await? {
        filter.push(PEOPLE_IN_COMPANIES);
        binds.push(("xl_companies", serde_json::Value::from(companies)));
    }
    crate::page::read(
        handle,
        crate::page::Source {
            table: "app_user",
            fields: USER_FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        |user: &User| crate::page::Cursor::by_id(user.id.clone()),
    )
    .await
}

/// A person deletes their own account (spec 014): their
/// address, name and password go, and with them every session, code,
/// notification and conversation with the team of theirs. What they wrote in
/// a group channel goes with them; what they wrote on a record stays, said
/// by a former colleague. What stays is the id the workspace's records name,
/// under an address that can receive nothing (`deleted-…@deleted.invalid`), so
/// a result they entered still says it was entered by somebody, and the audit
/// chain keeps what they did, which the workspace must. The address is free to
/// be invited again as somebody new.
///
/// A last owner with anybody else still able to sign in is refused, by the
/// database's own rule: they hand the workspace over first. Alone, they may,
/// and the workspace closes with them. Every delegation an owner gave ends in
/// the same transaction; the caller writes each lapse in the chain.
pub async fn delete_account(handle: &Handle, user_id: &str) -> Result<()> {
    let user = get_by_id(handle, user_id).await?;
    if user.state()? == UserState::Deleted {
        return Ok(());
    }
    let left = ["deleted-", &user.id.to_lowercase()].concat();
    let response = handle
        .conn()
        .query(
            "BEGIN TRANSACTION;
             UPDATE type::record('app_user', $id) SET
                 email = $address, name = $left, state = 'deleted',
                 password_hash = NONE, passkey_user_id = NONE,
                 failed_attempts = 0, locked_until = NONE, language = NONE, version += 1;
             -- The authority an owner lent ends with them, as it does when
             -- they are closed or demoted (spec 149).
             UPDATE app_user SET delegation = NONE, version += 1
                 WHERE delegation.owner = $id;
             DELETE session WHERE user = type::record('app_user', $id);
             -- Their passkeys and any registration still waiting (spec 206).
             DELETE passkey WHERE user = type::record('app_user', $id);
             DELETE passkey_ceremony WHERE user = type::record('app_user', $id);
             -- Their authenticator app, and any secret being set up (spec 080).
             DELETE authenticator WHERE user = type::record('app_user', $id);
             DELETE authenticator_setup WHERE user = type::record('app_user', $id);
             UPDATE api_key SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $id) AND revoked_at = NONE;
             DELETE login_code WHERE user = type::record('app_user', $id);
             -- Their binding to a single sign-on provider's subject (spec 074).
             DELETE sso_binding WHERE user = type::record('app_user', $id);
             -- Their name in a directory (spec 178, B53): the only thing kept.
             DELETE ldap_person WHERE user = type::record('app_user', $id);
             DELETE ldap_link WHERE user = type::record('app_user', $id);
             -- A browser they asked to be told on (spec 178, B47), and the
             -- auth secret sealed for that browser.
             LET $endpoints = (SELECT VALUE endpoint FROM push_subscription
                 WHERE user = type::record('app_user', $id));
             DELETE (SELECT VALUE id FROM push_auth WHERE endpoint IN $endpoints);
             DELETE push_subscription WHERE user = type::record('app_user', $id);
             -- Their menu, which is theirs and not the workspace's (spec 153).
             DELETE type::record('menu_choice', $id);
             -- How often they opened each screen, which is theirs too (spec 153).
             DELETE screen_open WHERE person = $id;
             -- The screens they starred, which are theirs too (spec 153).
             DELETE type::record('menu_star', $id);
             -- That they were shown the tour, which is theirs too (spec 153).
             DELETE type::record('menu_tour', $id);
             DELETE notification WHERE user = $id;
             -- A filter they saved, shared or not, goes with them (spec 178).
             DELETE saved_filter WHERE user = $id;
             -- A dashboard they built goes with them too (spec 178).
             DELETE saved_dashboard WHERE user = $id;
             -- What they sent stays with the people it was for, said by nobody
             -- (spec 075).
             UPDATE notification SET sender = NONE, params.from = NONE WHERE sender = $id;
             -- Their conversations with the team go with them (spec 036).
             LET $threads = SELECT VALUE id FROM support_thread
                 WHERE author = type::record('app_user', $id);
             DELETE support_message WHERE thread IN $threads;
             DELETE support_thread WHERE author = type::record('app_user', $id);
             -- What they wrote on a record is the work's record: it stays
             -- until its years end, said by a former colleague, and they are
             -- told of nothing any more. Their conversations with another
             -- person go, from the other's side too, and so does the rule they
             -- accepted (spec 077; A33, under the KVKK Board's principle
             -- decision 2026/2035).
             UPDATE talk_message SET by = NONE WHERE by = $id;
             DELETE talk_reader WHERE person = $id;
             LET $chats = SELECT VALUE id FROM chat WHERE one = $id OR other = $id;
             LET $links = (SELECT VALUE 'chat:' + record::id(id) FROM $chats);
             DELETE (SELECT VALUE id FROM notification WHERE link IN $links);
             DELETE chat_message WHERE talk IN $chats;
             DELETE chat_reader WHERE talk IN $chats;
             DELETE chat WHERE id IN $chats;
             DELETE type::record('chat_rule', $id);
             -- A group channel is messaging between colleagues, not a record:
             -- what this person wrote there goes with their account, its line
             -- saying it was taken back, and no mention of them stays on
             -- anybody else's message (spec 178, B41).
             UPDATE channel_message SET mentions = array::filter(
                     mentions, |$p| $p != type::record('app_user', $id))
                 WHERE type::record('app_user', $id) IN mentions;
             UPDATE channel_message SET
                     by = NONE, text = NONE, taken_back_at = time::now(), mentions = []
                 WHERE by = $id;
             DELETE channel_member WHERE person = type::record('app_user', $id);
             DELETE known_device WHERE user = type::record('app_user', $id);
             DELETE second_step_invite WHERE user = type::record('app_user', $id);
             -- Their conversations with the assistant, and what it remembers
             -- of them (spec 095).
             LET $asked = SELECT VALUE id FROM agent_conversation
                 WHERE person = type::record('app_user', $id);
             DELETE agent_turn WHERE conversation IN $asked;
             DELETE agent_conversation WHERE id IN $asked;
             DELETE agent_memory WHERE person = type::record('app_user', $id);
             -- Their own mail grant goes with the account (spec 178).
             DELETE type::record('person_account', $id);
             DELETE type::record('person_oauth', $id);
             COMMIT TRANSACTION;",
        )
        .bind(("id", user.id.clone()))
        .bind(("address", [left.as_str(), "@deleted.invalid"].concat()))
        .bind(("left", left.clone()))
        .await
        .map_err(AppError::from)?;
    response.check().map_err(AppError::from)?;
    Ok(())
}

/// One person, by e-mail.
pub async fn get_user(handle: &Handle, email: &str) -> Result<User> {
    find_by_email(handle, &normalise_email(email))
        .await?
        .ok_or_else(|| AppError::not_found("identity.user_not_found"))
}

/// One person, by the id a session carries.
pub async fn get_by_id(handle: &Handle, user_id: &str) -> Result<User> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {USER_FIELDS} FROM type::record('app_user', $id)"
        ))
        .bind(("id", user_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<User> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("identity.user_not_found"))
}

/// Give someone a password, or replace the one they have. Every session of
/// theirs ends: a password change that leaves old tokens working is not a
/// password change.
pub async fn set_password(handle: &Handle, email: &str, password: &str) -> Result<User> {
    let user = get_user(handle, email).await?;
    let hash = hash_password(password)?;
    // The new hash and the end of every old session are one transaction. A
    // crash, or a refusal, between the two would leave the new password
    // working on a token that was issued for the old one.
    let mut committed = handle
        .guarded(format!(
            "UPDATE type::record('app_user', $id) SET
                 password_hash = $hash, state = 'active',
                 failed_attempts = 0, locked_until = NONE, version += 1;
             UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $id) AND revoked_at IS NONE;
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));"
        ))
        .bind("id", user.id.clone())
        .bind("hash", hash)
        .run()
        .await?;
    let row: Option<User> = committed.answer()?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}

/// Close an account, or open it again.
///
/// Closing ends every session the person holds, in the same call: an account
/// that is closed while its owner is still signed in is not closed. The schema
/// refuses to close the last owner, as it refuses to demote them.
pub async fn set_state(handle: &Handle, email: &str, state: UserState) -> Result<User> {
    let user = get_user(handle, email).await?;
    if user.state()? == state {
        return Ok(user);
    }
    // Closing the account, ending every session, and ending the authority an
    // owner lent are one transaction. A crash between the state write and the
    // rest would leave the account closed with old tokens still live, which
    // come back the moment it is opened again; a manager would keep the
    // owner's authority after the owner had left.
    let end_sessions = state == UserState::Disabled;
    let end_delegations = end_sessions && user.role()? == Role::Owner;
    let mut committed = handle
        .guarded(format!(
            "UPDATE type::record('app_user', $id) SET state = $state, version += 1;
             IF $end_sessions {{
                 UPDATE session SET revoked_at = time::now()
                     WHERE user = type::record('app_user', $id) AND revoked_at IS NONE;
             }};
             IF $end_delegations {{
                 UPDATE app_user SET delegation = NONE, version += 1
                     WHERE delegation.owner = $id;
             }};
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));"
        ))
        .bind("id", user.id.clone())
        .bind("state", state.as_str().to_string())
        .bind("end_sessions", end_sessions)
        .bind("end_delegations", end_delegations)
        .run()
        .await?;
    let row: Option<User> = committed.answer()?;
    let row = row.ok_or_else(|| AppError::internal("identity.not_updated"))?;
    // The mail grant is a host port (spec 178), so it cannot join this
    // transaction. Unwired, there is nothing to take.
    if matches!(state, UserState::Disabled | UserState::Deleted) {
        crate::person_account::revoke(handle, &user.id).await?;
    }
    Ok(row)
}

/// Change what someone may do. Their sessions end with the old authority: the
/// previous system got this right and it is worth keeping.
pub async fn set_role(handle: &Handle, email: &str, role: Role) -> Result<User> {
    let user = get_user(handle, email).await?;
    if user.role()? == role {
        return Ok(user);
    }
    // The new role, the end of every session that held the old one, and the
    // end of every delegation that named this owner are one transaction: a
    // manager must not keep an owner's authority after the owner has lost it.
    let end_delegations = user.role()? == Role::Owner && role != Role::Owner;
    let mut committed = handle
        .guarded(format!(
            "UPDATE type::record('app_user', $id) SET role = $role,
                 modules = IF $role IN ['owner', 'manager'] THEN NONE ELSE modules END,
                 delegation = IF $role = 'manager' THEN delegation ELSE NONE END,
                 version += 1;
             UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $id) AND revoked_at IS NONE;
             IF $end_delegations {{
                 UPDATE app_user SET delegation = NONE, version += 1
                     WHERE delegation.owner = $id;
             }};
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));"
        ))
        .bind("id", user.id.clone())
        .bind("role", role.as_str().to_string())
        .bind("end_delegations", end_delegations)
        .run()
        .await?;
    let row: Option<User> = committed.answer()?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}

/// One person narrowed to chosen modules, or opened to every module again
/// with none (spec 037). The list is kept sorted and without repeats; whether
/// each module is the workspace's, and who may narrow whom, the caller has
/// asked. A leader is never narrowed, and the database holds that too
/// (`leaders_are_not_narrowed`).
pub async fn set_modules(
    handle: &Handle,
    email: &str,
    modules: Option<Vec<String>>,
) -> Result<User> {
    let user = get_user(handle, email).await?;
    if modules.is_some() && matches!(user.role()?, Role::Owner | Role::Manager) {
        return Err(AppError::new("identity.leaders_are_not_narrowed").on_field("modules"));
    }
    let modules = modules.map(|mut modules| {
        modules.sort();
        modules.dedup();
        modules
    });
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('app_user', $id) SET modules = $modules ?? NONE, version += 1
             RETURN {USER_FIELDS}"
        ))
        .bind(("id", user.id.clone()))
        .bind(("modules", modules))
        .await
        .map_err(AppError::from)?;
    let row: Option<User> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}

/// The added list, sorted and unique. Empty is stored as none (spec 149).
pub(crate) async fn store_added(handle: &Handle, id: &str, mut added: Vec<String>) -> Result<User> {
    added.sort();
    added.dedup();
    let stored = if added.is_empty() { None } else { Some(added) };
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('app_user', $id) SET added = $added ?? NONE, version += 1
             RETURN {USER_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("added", stored))
        .await
        .map_err(AppError::from)?;
    let row: Option<User> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}

/// Every delegation that names this owner (spec 149): the manager who holds
/// it and the delegation itself. A manager's copy of an owner's authority must
/// not outlive the owner's own, so a demotion or a closed account ends these.
pub(crate) async fn delegations_held_for(
    handle: &Handle,
    owner: &str,
) -> Result<Vec<(String, Delegation)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, delegation FROM app_user
             WHERE delegation.owner = $owner",
        )
        .bind(("owner", owner.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mut held = Vec::new();
    for row in rows {
        let Some(delegation) = row.get("delegation").filter(|value| !value.is_null()) else {
            continue;
        };
        let manager = row["id"].as_str().unwrap_or_default().to_string();
        let delegation: Delegation = serde_json::from_value(delegation.clone()).map_err(|err| {
            tracing::error!(error = %err, "a delegation could not be read back");
            AppError::internal("identity.not_updated")
        })?;
        held.push((manager, delegation));
    }
    Ok(held)
}

/// One delegation, or none when it is taken back (spec 149).
pub(crate) async fn store_delegation(
    handle: &Handle,
    id: &str,
    delegation: Option<Delegation>,
) -> Result<User> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('app_user', $id) SET delegation = $delegation ?? NONE, version += 1
             RETURN {USER_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("delegation", delegation))
        .await
        .map_err(AppError::from)?;
    let row: Option<User> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}
