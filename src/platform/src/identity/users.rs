use super::*;

/// What stands before the hash of a password somebody else set, until the
/// account's own person chooses one: whoever set it knows it. It is
/// `given:<who set it>:<hash>`. Signing in with it does not take the mark
/// away, because nobody can say which of the two signed in.
const GIVEN: &str = "given:";

/// The hash alone, whoever set the password.
pub(super) fn hash_alone(stored: String) -> String {
    stored
        .strip_prefix(GIVEN)
        .and_then(|rest| rest.split_once(':'))
        .map(|(_, hash)| hash.to_string())
        .unwrap_or(stored)
}

/// Ends every living code and reset link of the account in `$who`: each was
/// made for what the account could do then.
macro_rules! end_living_codes {
    () => {
        "DELETE login_code WHERE user = $who AND used_at IS NONE;
         UPDATE password_reset SET used_at = time::now()
             WHERE user = $who AND used_at IS NONE;"
    };
}

/// Ends the ways into the account in `$who` that somebody else holds, before
/// it is given more than they were trusted with: a password they set, with the
/// sessions it opened, and an API key made by somebody who is no owner. An
/// account left with no password waits for a code again, as a new one does. A
/// password its own person chose stays. `$but` narrows which given ones end.
macro_rules! end_what_others_hold {
    ($($but:literal)?) => {
        concat!("LET $given = (SELECT VALUE id FROM $who
             WHERE string::starts_with(password_hash ?? '', 'given:')", $($but,)? ");
         IF array::len($given) > 0 {
             UPDATE $who SET password_hash = NONE,
                 state = IF state = 'active' THEN 'invited' ELSE state END;
             UPDATE session SET revoked_at = time::now()
                 WHERE user = $who AND revoked_at IS NONE;
         };
         UPDATE api_key SET revoked_at = time::now()
             WHERE user = $who AND revoked_at = NONE AND created_by != $who
               AND created_by.role != NONE AND created_by.role != 'owner';")
    };
}

/// What a change of role from `$was` to `$becomes` ends for `$who`, run before
/// the role is written. The direct change and the approved one run this same
/// text (`actions::people::sensitive_effects`). Only a step down leaves a
/// password somebody else set: it then opens less than it was given for.
macro_rules! end_ways_in_of_the_old_role {
    () => {
        concat!(
            "LET $was = (SELECT VALUE role FROM $who)[0];",
            crate::identity::end_living_codes!(),
            "IF !($was = 'owner' OR $becomes = 'staff'
                 OR ($was = 'manager' AND $becomes != 'owner')) {",
            crate::identity::end_what_others_hold!(),
            "};"
        )
    };
}

pub(crate) use {end_living_codes, end_ways_in_of_the_old_role, end_what_others_hold};

const PEOPLE_IN_COMPANIES: &str =
    "id IN (SELECT VALUE user FROM company_member WHERE record::id(company) IN $xl_companies)";

async fn people_scope(handle: &Handle) -> Result<Option<Vec<String>>> {
    let scope = handle.company_scope();
    if !scope.restricted || companies(handle).await?.len() == 1 {
        return Ok(None);
    }
    Ok(Some(scope.companies))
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
    // By address or by name (spec 008). A deleted account is nobody to list
    // (spec 014).
    let companies = people_scope(handle).await?;
    let filter: &[&str] = match (page.searched().is_some(), companies.is_some()) {
        (true, true) => &[
            "state != 'deleted'",
            "fn::fold_key(email) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(name) CONTAINS fn::fold_key($query)",
            PEOPLE_IN_COMPANIES,
        ],
        (true, false) => &[
            "state != 'deleted'",
            "fn::fold_key(email) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(name) CONTAINS fn::fold_key($query)",
        ],
        (false, true) => &["state != 'deleted'", PEOPLE_IN_COMPANIES],
        (false, false) => &["state != 'deleted'"],
    };
    let mut binds = page.query_binds();
    if let Some(companies) = companies {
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
            filter,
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

/// The password a person chose for their own account. Every session of theirs
/// ends: a password change that leaves old tokens working is not a password
/// change.
pub async fn set_password(handle: &Handle, email: &str, password: &str) -> Result<User> {
    store_password(handle, email, hash_password(password)?).await
}

/// A password somebody else gives an account, which they therefore know. It
/// opens the account until its person chooses their own, and does not survive
/// the account being given more ([`set_role`]).
pub(crate) async fn give_password(
    handle: &Handle,
    email: &str,
    password: &str,
    by: &str,
) -> Result<User> {
    let hash = hash_password(password)?;
    store_password(handle, email, format!("{GIVEN}{by}:{hash}")).await
}

async fn store_password(handle: &Handle, email: &str, hash: String) -> Result<User> {
    let user = get_user(handle, email).await?;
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
/// previous system got this right and it is worth keeping. So does every
/// living code, and, when they are given more, a password somebody else set.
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
            "LET $who = type::record('app_user', $id);
             LET $becomes = $role;
             {ends}
             UPDATE type::record('app_user', $id) SET role = $role,
                 modules = IF $role IN ['owner', 'manager'] THEN NONE ELSE modules END,
                 delegation = IF $role = 'manager' THEN delegation ELSE NONE END,
                 version += 1;
             UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $id) AND revoked_at IS NONE;
             IF $end_delegations {{
                 UPDATE app_user SET delegation = NONE, version += 1
                     WHERE delegation.owner = $id;
             }};
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));",
            ends = end_ways_in_of_the_old_role!(),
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

/// Whether somebody else could sign in here as an owner if this one were not:
/// the database's own rule about the last owner, asked before a screen offers
/// a role it would refuse.
pub(crate) async fn is_the_last_owner(handle: &Handle, user: &User) -> Result<bool> {
    if user.role()? != Role::Owner {
        return Ok(false);
    }
    let mut response = handle
        .conn()
        .query(
            "RETURN count(SELECT id FROM app_user
                 WHERE role = 'owner' AND state = 'active'
                   AND id != type::record('app_user', $id))",
        )
        .bind(("id", user.id.clone()))
        .await
        .map_err(AppError::from)?;
    let others: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(others.unwrap_or(0) == 0)
}

/// What an account is given beside its role: a permission, or an owner's
/// authority. Every living code of it ends first, and what somebody else
/// holds to get in, as with a higher role ([`set_role`]), but for a password
/// an owner set: an owner gains nothing from what an owner gives here.
async fn store_more(handle: &Handle, id: &str, set: &str, more: serde_json::Value) -> Result<User> {
    let mut committed = handle
        .guarded(format!(
            "LET $who = type::record('app_user', $id);
             {codes} {held}
             UPDATE $who SET {set}, version += 1;
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));",
            codes = end_living_codes!(),
            held = end_what_others_hold!(
                " AND array::len(SELECT VALUE id FROM app_user WHERE role = 'owner'
                    AND record::id(id) = string::split($parent.password_hash, ':')[1]) = 0"
            ),
        ))
        .bind("id", id.to_string())
        .bind("more", more)
        .run()
        .await?;
    let row: Option<User> = committed.answer()?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}

/// One permission more on an account (spec 149): the whole list as it is to be.
pub(crate) async fn add_permission(
    handle: &Handle,
    id: &str,
    mut added: Vec<String>,
) -> Result<User> {
    added.sort();
    added.dedup();
    store_more(handle, id, "added = $more", serde_json::json!(added)).await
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
    if let Some(delegation) = delegation {
        let until = delegation.until.map(|until| until.to_rfc3339());
        return store_more(
            handle,
            id,
            "delegation = { owner: $more.owner,
                 until: IF ($more.until ?? NONE) = NONE THEN NONE ELSE <datetime> $more.until END }",
            serde_json::json!({ "owner": delegation.owner, "until": until }),
        )
        .await;
    }
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('app_user', $id) SET delegation = NONE, version += 1
             RETURN {USER_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<User> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}
