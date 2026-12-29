use super::*;

/// What marks a way in that somebody else may hold too: `given:<who>`, the one
/// who set the password or was shown the code. It stands before a password's
/// hash (`given:<who>:<hash>`), on the session such a password or code opened
/// (`session.opened_by`), and first in a passkey made there
/// (`{"given":"<who>",…}`, a member an older program reads past), in the id of
/// an authenticator app set up there (`given:<who>:<id>`), and beside the sets
/// a program was lent there (`connector::tokens`). Who may be `console:7`, so
/// the hash is what follows the last colon.
///
/// Signing in never takes the mark away, because nobody can say which of the
/// two signed in. It is copied to what the session makes ([`who_else_knows`]),
/// and stays behind only when the session was opened by what reached the person
/// alone: a code or link sent to their address, or a passkey without a mark.
const GIVEN: &str = "given:";

pub(super) fn mark_of(who: &str) -> String {
    [GIVEN, who].concat()
}

/// A stored password as its mark and its hash.
pub(super) fn mark_and_hash(stored: String) -> (Option<String>, String) {
    match stored.rsplit_once(':') {
        Some((mark, hash)) if mark.starts_with(GIVEN) => (Some(mark.to_string()), hash.to_string()),
        _ => (None, stored),
    }
}

/// Sets `$mark` for what the session or key in `$from` makes for its own
/// person: who else may hold it, or none. One that has ended makes nothing. A
/// code an earlier build kept names nobody: that is somebody all the same.
/// The session is written, not only read, so a change of role that ends it at
/// this moment collides with this transaction instead of missing it.
macro_rules! who_else_knows {
    () => {
        "LET $here = (UPDATE type::record($from.table, $from.id) SET last_used_at = time::now()
             WHERE revoked_at IS NONE RETURN AFTER)[0];
         IF $here = NONE { THROW '{\"code\":\"identity.no_session\",\"status\":401}' };
         LET $mark = IF $here.opened_by = 'given:' { 'given:somebody' }
             ELSE IF string::starts_with($here.opened_by ?? '', 'given:') { $here.opened_by }
             ELSE IF $here.created_by != NONE AND $here.created_by != $here.user {
                 'given:' + <string> record::id($here.created_by)
             } ELSE { NONE };"
    };
}

/// `$from` for [`who_else_knows`]: the session a principal names, or its key.
pub(crate) fn made_in(session: &str) -> serde_json::Value {
    match session.strip_prefix(crate::apikeys::KIND) {
        Some(key) => serde_json::json!({ "table": "api_key", "id": key }),
        None => serde_json::json!({ "table": "session", "id": session }),
    }
}

/// True for an account in `$who` that keeps something to sign in with: a
/// password, or a passkey, which opens no invited account.
macro_rules! keeps_a_way_in {
    () => {
        "(password_hash != NONE OR (state != 'invited' AND array::len(SELECT VALUE id FROM passkey
             WHERE user = $who AND revoked_at IS NONE LIMIT 1) > 0))"
    };
}

/// True when its person is signed in somewhere, on a session the door reads.
macro_rules! is_signed_in {
    () => {
        "(array::len(SELECT VALUE id FROM session WHERE user = $who AND kind = 'person'
             AND revoked_at IS NONE AND expires_at > time::now()
             AND (stepped = true
                  OR (type::record('second_step_setting', 'the').required ?? false) = false)
             LIMIT 1) > 0)"
    };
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

/// Whether a mark ends here: it is one, it is not spared, and, where one
/// person's marks alone end (`$only`), it is theirs.
macro_rules! mark_ends {
    ($mark:expr) => {
        concat!(
            "(string::starts_with(",
            $mark,
            ", 'given:') AND !(",
            $mark,
            " IN $spared) AND ($only = NONE OR ",
            $mark,
            " = $only))"
        )
    };
}

/// The mark before the last colon of a text: a password's, an app's id.
macro_rules! mark_before {
    ($text:expr) => {
        concat!(
            "string::replace(",
            $text,
            ", ':' + array::last(string::split(",
            $text,
            ", ':')), '')"
        )
    };
}

/// Whether an API key of `$who` was made by, or is marked with, somebody whose
/// keys end here: anybody but its person, an owner in office, and the server
/// itself. Somebody with no account here is somebody else.
macro_rules! key_ends {
    () => {
        "(created_by != $who AND !(('given:' + <string> record::id(created_by)) IN $in_office)
          AND ($only = NONE OR ('given:' + <string> record::id(created_by)) = $only))"
    };
}

/// Ends what somebody else holds of the account in `$who`, before it is given
/// more than they were trusted with: everything that carries a mark (a
/// password, a passkey, an authenticator app, a program's access, a session)
/// and an API key made by somebody who is no owner. What its own person chose
/// stays. `$spared` holds the marks that end nothing here, `$only` the one mark
/// that ends, or none for all of them, and `$later` leaves a marked session to
/// the caller when nothing else ended that could open it again.
///
/// A program agreed to before its terms were written down says neither who
/// else held the session nor what the role was, so it ends too. And what the
/// account left running carries no mark of its own (a browser that is told, a
/// report that is sent, a rule that runs): it stops when a session or a key
/// somebody else could have held was good after it was made.
macro_rules! end_what_others_hold {
    () => {
        concat!(
            "LET $in_office = array::concat(['given:system', 'given:operator'],
                 (SELECT VALUE 'given:' + <string> record::id(id) FROM app_user
                      WHERE role = 'owner' AND state IN ['invited', 'active']));
             LET $until = array::max(array::concat(
                 (SELECT VALUE revoked_at ?? expires_at FROM session
                      WHERE user = $who AND kind != 'waiting' AND ",
            crate::identity::mark_ends!("(opened_by ?? '')"),
            "),
                 (SELECT VALUE revoked_at ?? expires_at ?? time::now() FROM api_key
                      WHERE user = $who AND ",
            crate::identity::key_ends!(),
            ")));
             IF $until != NONE {
                 DELETE push_auth WHERE endpoint IN (SELECT VALUE endpoint
                     FROM push_subscription WHERE user = $who AND set_at < $until);
                 DELETE push_subscription WHERE user = $who AND set_at < $until;
                 UPDATE report_schedule SET active = false, version += 1
                     WHERE made_by = $who AND active = true AND created_at < $until;
                 UPDATE automation_rule SET enabled = false, version += 1
                     WHERE owner = $who AND enabled = true;
             };
             LET $stored = (SELECT VALUE password_hash ?? '' FROM $who)[0];
             LET $by = ",
            crate::identity::mark_before!("$stored"),
            ";
             LET $given = ",
            crate::identity::mark_ends!("$by"),
            ";
             IF $given {
                 UPDATE $who SET password_hash = NONE, failed_attempts = 0, locked_until = NONE;
             };
             LET $passkeys = (UPDATE passkey SET revoked_at = time::now()
                 WHERE user = $who AND revoked_at IS NONE
                   AND string::starts_with(credential, '{\"given\":\"')
                   AND ",
            crate::identity::mark_ends!("('given:' + string::split(credential, '\"')[3])"),
            " RETURN VALUE id);
             DELETE authenticator WHERE user = $who AND ",
            crate::identity::mark_ends!(crate::identity::mark_before!("<string> record::id(id)")),
            ";
             LET $programs = (UPDATE connector SET disconnected_at = time::now()
                 WHERE person = <string> record::id($who) AND disconnected_at = NONE
                   AND (",
            crate::identity::mark_ends!("(lendings[WHERE id = 'given'][0].rights ?? '')"),
            " OR ($only = NONE AND (lendings[WHERE id = 'role'][0].rights ?? '') = ''))
                 RETURN VALUE record::id(id));
             UPDATE oauth_refresh SET spent_at = time::now()
                 WHERE connector IN $programs AND spent_at = NONE;
             UPDATE session SET revoked_at = time::now()
                 WHERE user = $who AND revoked_at IS NONE
                   AND ($given OR (($later = false OR array::len($passkeys) > 0) AND ",
            crate::identity::mark_ends!("(opened_by ?? '')"),
            "));
             UPDATE api_key SET revoked_at = time::now()
                 WHERE user = $who AND revoked_at = NONE AND ",
            crate::identity::key_ends!(),
            ";"
        )
    };
}

/// Whether an owner in `app_user` can get in with what is theirs to keep: a
/// password, a passkey, their single sign-on or the directory.
macro_rules! keeps_one_to_come_back {
    () => {
        "(password_hash != NONE OR { LET $theirs = $this.id;
             array::len(SELECT VALUE id FROM passkey
                 WHERE user = $theirs AND revoked_at IS NONE LIMIT 1) > 0
             OR array::len(SELECT VALUE id FROM sso_binding WHERE user = $theirs LIMIT 1) > 0
             OR array::len(SELECT VALUE id FROM ldap_person WHERE user = $theirs LIMIT 1) > 0 })"
    };
}

/// Whether the person in `app_user` has a living session, as the door reads
/// it, that is also what `$more` asks.
macro_rules! a_living_session {
    ($more:expr) => {
        concat!(
            "{ LET $inside = $this.id;
               array::len(SELECT VALUE id FROM session WHERE user = $inside AND kind = 'person'
                 AND revoked_at IS NONE AND expires_at > time::now()
                 AND (stepped = true
                      OR (type::record('second_step_setting', 'the').required ?? false) = false)
                 ",
            $more,
            " LIMIT 1) > 0 }"
        )
    };
}

/// What an owner in `$who` holds of other accounts ends as they stop being one
/// (lowered, closed or erased; run after that is written): the keys they made
/// for others, and what carries their mark on every account that is more than
/// plain staff, as if it were given that now.
///
/// Then somebody has to be left who can get in as an owner. A session another
/// owner opened with a code this one was shown ends too, unless nobody else is
/// left: a code is spent once, so whoever is in is in, and nothing opens it
/// again. With no owner left who can get in, the whole of it is refused, as it
/// is for the last owner. `$mails` says whether the operator's mail server sends
/// this workspace's mail; a code sent there is a way in for everybody.
macro_rules! end_what_a_former_owner_holds {
    () => {
        concat!(
            "LET $former = 'given:' + <string> record::id($who);
             UPDATE api_key SET revoked_at = time::now()
                 WHERE created_by = $who AND user != $who AND revoked_at = NONE;
             FOR $one IN (SELECT VALUE id FROM app_user
                     WHERE id != $who AND state != 'deleted'
                       AND (role != 'staff' OR array::len(added ?? []) > 0
                            OR delegation != NONE)) {
                 LET $who = $one;
                 LET $only = $former;
                 LET $spared = [];
                 LET $later = (SELECT VALUE role FROM $one)[0] = 'owner';
                 -- A code they were shown and nobody has used.
                 DELETE login_code WHERE user = $who AND used_at IS NONE
                     AND string::ends_with(<string> record::id(id), string::slice($former, 5));",
            crate::identity::end_what_others_hold!(),
            "    IF $later = false {",
            crate::identity::wait_for_a_code!(),
            "    };
             };
             LET $sends = ($mails ?? false)
                 OR array::len(SELECT VALUE id FROM mail_server LIMIT 1) > 0;
             LET $sure = (SELECT VALUE id FROM app_user
                 WHERE id != $who AND role = 'owner' AND state = 'active' AND (",
            crate::identity::keeps_one_to_come_back!(),
            " OR ",
            crate::identity::a_living_session!("AND (opened_by ?? '') != $former"),
            "));
             IF $sends OR array::len($sure) > 0 {
                 UPDATE session SET revoked_at = time::now()
                     WHERE opened_by = $former AND user != $who AND user.role = 'owner'
                       AND revoked_at IS NONE;
             } ELSE {
                 LET $inside = (SELECT VALUE id FROM app_user
                     WHERE id != $who AND role = 'owner' AND state = 'active' AND ",
            crate::identity::a_living_session!(""),
            ");
                 IF array::len($inside) = 0
                     AND ((SELECT VALUE state FROM $who)[0] != 'deleted'
                          OR array::len(SELECT VALUE id FROM app_user
                                 WHERE state IN ['invited', 'active'] LIMIT 1) > 0) {
                     THROW '{\"code\":\"identity.last_owner\",\"field\":\"role\"}'
                 };
             };"
        )
    };
}

/// An account in `$who` that nothing opens any more waits for a code again, as
/// a new one does, and does not count as an owner who could let others in.
macro_rules! wait_for_a_code {
    () => {
        concat!(
            "UPDATE $who SET state = 'invited' WHERE state = 'active' AND !",
            crate::identity::keeps_a_way_in!(),
            " AND !",
            crate::identity::is_signed_in!(),
            ";"
        )
    };
}

/// What a change of role from `$was` to `$becomes` ends for `$who`, run before
/// the role is written: every session and living code, and, unless it is a step
/// down, what somebody else holds. The direct change and the approved one run
/// this same text (`actions::people::sensitive_effects`).
macro_rules! end_ways_in_of_the_old_role {
    () => {
        concat!(
            "LET $was = (SELECT VALUE role FROM $who)[0];
             LET $spared = [];
             LET $only = NONE;
             LET $later = false;",
            crate::identity::end_living_codes!(),
            "UPDATE session SET revoked_at = time::now()
                 WHERE user = $who AND revoked_at IS NONE;
             IF !($was = 'owner' OR $becomes = 'staff'
                  OR ($was = 'manager' AND $becomes != 'owner')) {",
            crate::identity::end_what_others_hold!(),
            "};",
            crate::identity::wait_for_a_code!(),
        )
    };
}

pub(crate) use {
    a_living_session, end_living_codes, end_ways_in_of_the_old_role, end_what_a_former_owner_holds,
    end_what_others_hold, is_signed_in, keeps_a_way_in, keeps_one_to_come_back, key_ends,
    mark_before, mark_ends, wait_for_a_code, who_else_knows,
};

/// What opens an account now, for the page that says what is left to do.
#[derive(Debug, Clone, Copy, Deserialize, SurrealValue)]
pub(crate) struct WaysIn {
    /// A password or a passkey.
    pub(crate) keeps: bool,
    /// A session somewhere.
    pub(crate) signed_in: bool,
}

pub(crate) async fn ways_in(handle: &Handle, id: &str) -> Result<WaysIn> {
    let mut response = handle
        .conn()
        .query(concat!(
            "LET $who = type::record('app_user', $id);
             SELECT ",
            keeps_a_way_in!(),
            " AS keeps, ",
            is_signed_in!(),
            " AS signed_in FROM $who;"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<WaysIn> = response.take(1).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("identity.user_not_found"))
}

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
/// and the workspace closes with them. Every delegation an owner gave, and what
/// they hold of other accounts, end in the same transaction; the caller writes
/// each lapse in the chain.
pub async fn delete_account(handle: &Handle, user_id: &str) -> Result<()> {
    let user = get_by_id(handle, user_id).await?;
    if user.state()? == UserState::Deleted {
        return Ok(());
    }
    let left = ["deleted-", &user.id.to_lowercase()].concat();
    let ends: &'static str = concat!(
        "LET $who = type::record('app_user', $id);
             IF (SELECT VALUE role FROM $who)[0] = 'owner' {",
        end_what_a_former_owner_holds!(),
        "};"
    );
    handle
        .guarded(format!(
            "UPDATE type::record('app_user', $id) SET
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
             -- What they hold of other accounts, when they were an owner.
             {ends}"
        ))
        .bind("id", user.id.clone())
        .bind("address", [left.as_str(), "@deleted.invalid"].concat())
        .bind("left", left.clone())
        .bind("mails", crate::mail::configured())
        .run()
        .await?;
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

/// A password that is the account's own person's, on proof from outside the
/// workspace: a link sent to their address, or the server's own command. Every
/// session of theirs ends: a password change that leaves old tokens working is
/// not a password change.
pub async fn set_password(handle: &Handle, email: &str, password: &str) -> Result<User> {
    let id = get_user(handle, email).await?.id;
    let nobody = serde_json::Value::Null;
    store_password(handle, &id, password, "LET $mark = NONE;", nobody).await
}

/// The password somebody signed in chooses for their own account. It is theirs
/// alone only when what opened the session was ([`who_else_knows`]).
pub(crate) async fn choose_password(
    handle: &Handle,
    me: &Principal,
    password: &str,
) -> Result<User> {
    let session = me
        .session
        .as_deref()
        .ok_or_else(|| AppError::forbidden("auth.no_session_here"))?;
    let from = made_in(session);
    store_password(handle, &me.user, password, who_else_knows!(), from).await
}

/// A password somebody else gives an account, which they therefore know. It
/// opens the account until its person chooses their own, and does not survive
/// the account being given more ([`set_role`]). `target` and `by` are what the
/// caller was allowed on: either changed since, and nothing is stored.
pub(crate) async fn give_password(
    handle: &Handle,
    target: &User,
    password: &str,
    by: &Principal,
) -> Result<User> {
    let seen = |id: &str,
                role: &str,
                state: &str,
                added: &Option<Vec<String>>,
                held: &Option<Delegation>| {
        serde_json::json!({ "id": id, "role": role, "state": state,
            "added": added.clone().unwrap_or_default(),
            "lent": held.as_ref().map(|held| held.owner.as_str()).unwrap_or_default() })
    };
    let from = serde_json::json!({
        "mark": mark_of(&by.user),
        "seen": [
            seen(&target.id, &target.role, &target.state, &target.added, &target.delegation),
            seen(&by.user, by.role.as_str(), "active", &by.added, &by.delegation),
        ],
    });
    // The machine and an outside actor have no account to read again.
    let still = "LET $mark = $from.mark;
         FOR $one IN $from.seen {
             LET $now = (SELECT role, state, added ?? [] AS added, delegation.owner ?? '' AS lent
                 FROM type::record('app_user', $one.id))[0];
             IF $now != NONE AND ($now.role != $one.role OR $now.state != $one.state
                     OR $now.added != $one.added OR $now.lent != $one.lent) {
                 THROW '{\"code\":\"action.not_allowed\",\"status\":403}'
             };
         };";
    store_password(handle, &target.id, password, still, from).await
}

/// `mark` is the text that sets `$mark`, and refuses what may no longer be.
async fn store_password(
    handle: &Handle,
    id: &str,
    password: &str,
    mark: &'static str,
    from: serde_json::Value,
) -> Result<User> {
    // The new hash and the end of every old session are one transaction. A
    // crash, or a refusal, between the two would leave the new password
    // working on a token that was issued for the old one.
    let mut committed = handle
        .guarded(format!(
            "{mark}
             UPDATE type::record('app_user', $id) SET
                 password_hash = IF $mark = NONE {{ $hash }} ELSE {{ $mark + ':' + $hash }},
                 state = 'active', failed_attempts = 0, locked_until = NONE, version += 1;
             UPDATE session SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $id) AND revoked_at IS NONE;
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));"
        ))
        .bind("id", id)
        .bind("hash", hash_password(password)?)
        .bind("from", from)
        .run()
        .await?;
    let row: Option<User> = committed.answer()?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))
}

/// Close an account, or open it again.
///
/// Closing ends every session the person holds, in the same call: an account
/// that is closed while its owner is still signed in is not closed. The schema
/// refuses to close the last owner, as it refuses to demote them, and so does
/// this when no other owner could get in.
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
    let former: &'static str = end_what_a_former_owner_holds!();
    let mut committed = handle
        .guarded(format!(
            "LET $who = type::record('app_user', $id);
             UPDATE type::record('app_user', $id) SET state = $state, version += 1;
             IF $end_sessions {{
                 UPDATE session SET revoked_at = time::now()
                     WHERE user = type::record('app_user', $id) AND revoked_at IS NONE;
             }};
             IF $end_delegations {{
                 UPDATE app_user SET delegation = NONE, version += 1
                     WHERE delegation.owner = $id;
                 {former}
             }};
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));"
        ))
        .bind("id", user.id.clone())
        .bind("state", state.as_str().to_string())
        .bind("end_sessions", end_sessions)
        .bind("end_delegations", end_delegations)
        .bind("mails", crate::mail::configured())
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
    // So does what they hold of others' accounts as an owner.
    let ends: &'static str = end_ways_in_of_the_old_role!();
    let former: &'static str = end_what_a_former_owner_holds!();
    let mut committed = handle
        .guarded(format!(
            "LET $who = type::record('app_user', $id);
             LET $becomes = $role;
             {ends}
             UPDATE type::record('app_user', $id) SET role = $role,
                 modules = IF $role IN ['owner', 'manager'] THEN NONE ELSE modules END,
                 delegation = IF $role = 'manager' THEN delegation ELSE NONE END,
                 version += 1;
             IF $end_delegations {{
                 UPDATE app_user SET delegation = NONE, version += 1
                     WHERE delegation.owner = $id;
                 {former}
             }};
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));"
        ))
        .bind("id", user.id.clone())
        .bind("role", role.as_str().to_string())
        .bind("end_delegations", end_delegations)
        .bind("mails", crate::mail::configured())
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

/// Whether nobody else would be left who can get in as an owner, were this one
/// none: what [`end_what_a_former_owner_holds`] and the database's own rule refuse,
/// asked before a screen offers a role they would. What this owner knows of
/// another's way in ends with their ownership, so it does not count.
pub(crate) async fn is_the_last_owner(handle: &Handle, user: &User) -> Result<bool> {
    if user.role()? != Role::Owner {
        return Ok(false);
    }
    let mails = crate::mail_server::through(handle).await?.is_some();
    let left: Option<bool> = handle
        .conn()
        .query(concat!(
            "LET $me = 'given:' + $id;
             LET $mine = '{\"given\":\"' + $id + '\"';
             RETURN array::len(SELECT VALUE id FROM app_user
                 WHERE role = 'owner' AND state = 'active' AND id != type::record('app_user', $id)
                   AND ($mails
                     OR (password_hash != NONE AND ",
            mark_before!("password_hash"),
            " != $me)
                     OR { LET $theirs = $this.id;
                          array::len(SELECT VALUE id FROM passkey
                              WHERE user = $theirs AND revoked_at IS NONE
                                AND !string::starts_with(credential, $mine) LIMIT 1) > 0
                          OR array::len(SELECT VALUE id FROM sso_binding
                              WHERE user = $theirs LIMIT 1) > 0
                          OR array::len(SELECT VALUE id FROM ldap_person
                              WHERE user = $theirs LIMIT 1) > 0 }
                     OR { LET $theirs = $this.id;
                          LET $bare = $this.password_hash = NONE
                              AND array::len(SELECT VALUE id FROM passkey
                                  WHERE user = $theirs AND revoked_at IS NONE LIMIT 1) = 0;
                          ",
            a_living_session!("AND ((opened_by ?? '') != $me OR $bare)"),
            " })
                 LIMIT 1) > 0;"
        ))
        .bind(("id", user.id.clone()))
        .bind(("mails", mails))
        .await
        .map_err(AppError::from)?
        .take(2)
        .map_err(AppError::from)?;
    Ok(left != Some(true))
}

/// The other owners who could show this one a code.
#[derive(Debug, Clone, Copy, Deserialize, SurrealValue)]
pub(crate) struct OtherOwners {
    /// One can come back whenever they like: a password, a passkey, their
    /// single sign-on or the directory.
    pub(crate) comes_back: bool,
    /// One can now: they come back, or are signed in.
    pub(crate) now: bool,
}

pub(crate) async fn other_owners(handle: &Handle, id: &str) -> Result<OtherOwners> {
    let found: Option<OtherOwners> = handle
        .conn()
        .query(concat!(
            "LET $others = (SELECT ",
            keeps_one_to_come_back!(),
            " AS keeps, ",
            a_living_session!(""),
            " AS inside FROM app_user
                 WHERE role = 'owner' AND state = 'active'
                   AND id != type::record('app_user', $id));
             RETURN { comes_back: true IN $others.keeps,
                 now: true IN $others.keeps OR true IN $others.inside };"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(1)
        .map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("identity.not_updated"))
}

/// What an account is given beside its role: a permission, or an owner's
/// authority. Every living code of it ends first, and what somebody else
/// holds to get in, as with a higher role ([`set_role`]), but for what an owner
/// holds: an owner gains nothing from what an owner gives here.
async fn store_more(
    handle: &Handle,
    id: &str,
    set: &'static str,
    more: serde_json::Value,
) -> Result<User> {
    let ends: &'static str = concat!(
        end_living_codes!(),
        end_what_others_hold!(),
        wait_for_a_code!()
    );
    let mut committed = handle
        .guarded(format!(
            "LET $who = type::record('app_user', $id);
             LET $spared = (SELECT VALUE 'given:' + <string> record::id(id) FROM app_user
                 WHERE role = 'owner' AND state IN ['invited', 'active']);
             LET $only = NONE;
             LET $later = false;
             {ends}
             UPDATE $who SET {set}, version += 1;
             RETURN (SELECT {USER_FIELDS} FROM ONLY type::record('app_user', $id));",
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
