use super::*;

/// What marks a way in that somebody else may hold too: `given:` and who they
/// are, with commas between. A name alone is somebody who knows it: they set
/// the password, were shown the code or made the key, or could sign in as
/// whoever did. `~` before a name is somebody who could only have been signed in
/// where its own person made it. So a manager's password is `given:M`, one its
/// person then chose is `given:~M`, and one given by B, signed in with a password
/// A had set, is `given:B,A`.
///
/// It stands before a password's hash (`<mark>:<hash>`), on the session such a
/// password or code opened (`session.opened_by`) and on a key (`api_key.given`),
/// first in a passkey made there (`{"given":"<who>",…}`, a member an older
/// program reads past), in the id of an authenticator app (`<mark>:<id>`), after
/// a shown code's own, and beside the sets a program was lent
/// (`connector::tokens`). Who may be `console:7`, so the hash is what follows the
/// last colon.
///
/// Signing in never takes the mark away, because nobody can say which of the
/// two signed in. It stays behind only when the session was opened by what
/// reached the person alone: a code or link sent to their address, or a
/// passkey without a mark.
const GIVEN: &str = "given:";

/// The mark of a session opened by a code these were shown. It is spent, so
/// none of them knows a way in any more; one of them may be who is in. A code
/// an earlier build kept names nobody: that is somebody all the same.
pub(super) fn mark_of_who_saw(who: &str) -> String {
    let who = if who.is_empty() { "somebody" } else { who };
    [GIVEN, "~", &who.replace('~', "").replace(',', ",~")].concat()
}

/// A stored password as its mark and its hash.
pub(super) fn mark_and_hash(stored: String) -> (Option<String>, String) {
    match stored.rsplit_once(':') {
        Some((mark, hash)) if mark.starts_with(GIVEN) => (Some(mark.to_string()), hash.to_string()),
        _ => (None, stored),
    }
}

/// The mark on an API key. One from an earlier build has its maker.
macro_rules! key_mark {
    () => {
        "(given ?? IF created_by != NONE AND created_by != user {
              'given:' + <string> record::id(created_by) } ELSE { '' })"
    };
}

/// Sets `$mark`, the one place a mark is written: for what the session or key
/// in `$from` makes for its own person, or, with `$from.giver`, for what that
/// person gives somebody else there. Whoever could have been in that session
/// goes with either. A session that has ended makes and gives nothing. It is
/// written, not only read, so a change of role that ends it at this moment
/// collides with this transaction instead of missing it.
macro_rules! who_else_knows {
    () => {
        concat!(
            "LET $here = IF $from.id = NONE { NONE } ELSE {
                 (UPDATE type::record($from.table, $from.id) SET last_used_at = time::now()
                     WHERE revoked_at IS NONE RETURN AFTER)[0] };
             IF $from.id != NONE AND $here = NONE {
                 THROW '{\"code\":\"identity.no_session\",\"status\":401}'
             };
             LET $held = IF $from.table = 'api_key' { (SELECT VALUE ",
            crate::identity::key_mark!(),
            " FROM $here.id)[0] } ELSE { $here.opened_by ?? '' };
             LET $others = IF string::starts_with($held, 'given:') {
                 string::split(string::slice($held, 6), ',') } ELSE { [] };
             LET $mark = IF $from.giver != NONE {
                 'given:' + array::join(array::distinct(array::concat([$from.giver], $others)), ',')
             } ELSE IF array::len($others) > 0 {
                 'given:~' + string::replace(string::replace(
                     array::join($others, ','), '~', ''), ',', ',~')
             } ELSE { NONE };"
        )
    };
}

/// `$from` for [`who_else_knows`]: the session a principal names, or its key.
pub(crate) fn made_in(session: &str) -> serde_json::Value {
    match session.strip_prefix(crate::apikeys::KIND) {
        Some(key) => serde_json::json!({ "table": "api_key", "id": key }),
        None => serde_json::json!({ "table": "session", "id": session }),
    }
}

/// The same for what `by` gives somebody else.
pub(crate) fn given_by(by: &Principal) -> serde_json::Value {
    let mut from = by
        .session
        .as_deref()
        .map_or_else(|| serde_json::json!({}), made_in);
    from["giver"] = by.user.as_str().into();
    from
}

/// Whether the account at hand has a passkey, that is also what `$more` asks.
macro_rules! has_a_passkey {
    ($more:expr) => {
        concat!(
            "{ LET $theirs = $this.id;
               array::len(SELECT VALUE id FROM passkey
                   WHERE user = $theirs AND revoked_at IS NONE ",
            $more,
            " LIMIT 1) > 0 }"
        )
    };
}

/// True for an account that keeps something to sign in with: a password, or a
/// passkey, which opens no invited account.
macro_rules! keeps_a_way_in {
    () => {
        concat!(
            "(password_hash != NONE OR (state != 'invited' AND ",
            crate::identity::has_a_passkey!(""),
            "))"
        )
    };
}

/// Whether the account's single sign-on or directory opens it.
macro_rules! is_vouched_for {
    () => {
        "{ LET $theirs = $this.id;
           array::len(SELECT VALUE id FROM sso_binding WHERE user = $theirs LIMIT 1) > 0
           OR array::len(SELECT VALUE id FROM ldap_person WHERE user = $theirs LIMIT 1) > 0 }"
    };
}

/// Whether an owner can come back with what is theirs to keep: a password, a
/// passkey, their single sign-on or the directory.
macro_rules! keeps_one_to_come_back {
    () => {
        concat!(
            "(password_hash != NONE OR ",
            crate::identity::has_a_passkey!(""),
            " OR ",
            crate::identity::is_vouched_for!(),
            ")"
        )
    };
}

/// Whether a session is a person's and one the door reads.
macro_rules! is_living {
    () => {
        "kind = 'person' AND revoked_at IS NONE AND expires_at > time::now()
         AND (stepped = true
              OR (type::record('second_step_setting', 'the').required ?? false) = false)"
    };
}

/// Whether the account's person is signed in somewhere.
macro_rules! is_signed_in {
    () => {
        concat!(
            "{ LET $theirs = $this.id;
               array::len(SELECT VALUE id FROM session WHERE user = $theirs AND ",
            crate::identity::is_living!(),
            " LIMIT 1) > 0 }"
        )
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

/// The names in a mark, whether they know what carries it or not.
macro_rules! names_in {
    ($mark:expr) => {
        concat!(
            "string::split(string::replace(string::slice(",
            $mark,
            ", 6), '~', ''), ',')"
        )
    };
}

/// Whether a mark ends here: it names `$former`, or, where nobody is leaving,
/// anybody who is not in `$spared`.
macro_rules! mark_ends {
    ($mark:expr, $spared:expr) => {
        concat!(
            "(string::starts_with(",
            $mark,
            ", 'given:') AND ($former IN ",
            crate::identity::names_in!($mark),
            " OR ($former = NONE AND array::len(array::complement(",
            crate::identity::names_in!($mark),
            ", ",
            $spared,
            ")) > 0)))"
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

/// Whether `$former` knows what carries this mark, not only could have been
/// there when it was made.
macro_rules! former_knows {
    ($mark:expr) => {
        concat!(
            "($former IN string::split(string::slice(",
            $mark,
            ", 6), ','))"
        )
    };
}

/// Ends what somebody else holds of the accounts in `$whom`, before one is given
/// more than they were trusted with, or as an owner leaves: everything that
/// carries a mark that ends here ([`mark_ends`]). What a person's own ways made
/// stays. One statement a table, however many accounts there are.
///
/// An owner in office and the server itself are spared for a key, whatever
/// `$spared` says. A program agreed to before its terms were written down says
/// neither who else held the session nor what the role was, so it ends when
/// the account is given more. And what the account left running carries no mark
/// (a browser that is told, a report that is sent, a rule that runs): it stops
/// when a session or a key somebody else could have held was good after it was
/// made. `$lost` is left with the accounts that lost something here.
macro_rules! end_what_others_hold {
    () => {
        concat!(
            "LET $in_office = array::concat(['system', 'operator'],
                 (SELECT VALUE <string> record::id(id) FROM app_user
                      WHERE role = 'owner' AND state IN ['invited', 'active']));
             LET $good = array::concat(
                 (SELECT <string> record::id(user) AS who, revoked_at ?? expires_at AS at
                      FROM session WHERE user IN $whom AND kind != 'waiting' AND ",
            crate::identity::mark_ends!("(opened_by ?? '')", "$spared"),
            "),
                 (SELECT <string> record::id(user) AS who,
                          revoked_at ?? expires_at ?? time::now() AS at
                      FROM api_key WHERE user IN $whom AND ",
            crate::identity::mark_ends!(crate::identity::key_mark!(), "$in_office"),
            "));
             IF array::len($good) > 0 {
                 LET $until = object::from_entries((SELECT VALUE [who, at]
                     FROM (SELECT who, time::max(at) AS at FROM $good GROUP BY who)));
                 LET $told = (DELETE push_subscription WHERE user IN $whom
                     AND set_at < $until[<string> record::id(user)] RETURN BEFORE);
                 DELETE push_auth WHERE endpoint IN $told.endpoint;
                 UPDATE report_schedule SET active = false, version += 1
                     WHERE active = true AND created_at < $until[<string> record::id(made_by)];
                 UPDATE automation_rule SET enabled = false, version += 1
                     WHERE enabled = true AND created_at < $until[<string> record::id(owner)];
             };
             LET $given = (UPDATE $whom SET
                     password_hash = NONE, failed_attempts = 0, locked_until = NONE
                 WHERE ",
            crate::identity::mark_ends!(
                crate::identity::mark_before!("(password_hash ?? '')"),
                "$spared"
            ),
            " RETURN VALUE id);
             LET $passkeys = (UPDATE passkey SET revoked_at = time::now()
                 WHERE user IN $whom AND revoked_at IS NONE
                   AND string::starts_with(credential, '{\"given\":\"')
                   AND ",
            crate::identity::mark_ends!(
                "('given:' + string::split(credential, '\"')[3])",
                "$spared"
            ),
            " RETURN VALUE user);
             DELETE authenticator WHERE user IN $whom AND ",
            crate::identity::mark_ends!(
                crate::identity::mark_before!("<string> record::id(id)"),
                "$spared"
            ),
            ";
             LET $programs = (UPDATE connector SET disconnected_at = time::now()
                 WHERE person IN (SELECT VALUE <string> record::id(id) FROM $whom)
                   AND disconnected_at = NONE
                   AND (",
            crate::identity::mark_ends!(
                "(lendings[WHERE id = 'given'][0].rights ?? '')",
                "$spared"
            ),
            " OR ($former = NONE AND (lendings[WHERE id = 'role'][0].rights ?? '') = ''))
                 RETURN VALUE record::id(id));
             UPDATE oauth_refresh SET spent_at = time::now()
                 WHERE connector IN $programs AND spent_at = NONE;
             LET $sessions = (UPDATE session SET revoked_at = time::now()
                 WHERE user IN $whom AND revoked_at IS NONE AND (",
            crate::identity::mark_ends!("(opened_by ?? '')", "$spared"),
            " OR user IN $given) RETURN VALUE user);
             UPDATE api_key SET revoked_at = time::now()
                 WHERE user IN $whom AND revoked_at = NONE AND ",
            crate::identity::mark_ends!(crate::identity::key_mark!(), "$in_office"),
            ";
             UPDATE approval_delegation, delegation_asked SET ended_at = time::now()
                 WHERE ended_at = NONE AND lender IN $whom AND ",
            crate::identity::mark_ends!("(given ?? '')", "$spared"),
            ";
             LET $lost = array::distinct(array::concat($given, $passkeys, $sessions));"
        )
    };
}

/// An account in `$lost` that nothing opens any more waits for a code again, as
/// a new one does, and does not count as an owner who could let others in.
macro_rules! wait_for_a_code {
    ($more:expr) => {
        concat!(
            "LET $open = array::concat(
                 (SELECT VALUE user FROM passkey WHERE user IN $lost AND revoked_at IS NONE),
                 (SELECT VALUE user FROM session WHERE user IN $lost AND ",
            crate::identity::is_living!(),
            "));
             UPDATE $lost SET state = 'invited'
                 WHERE state = 'active' AND password_hash = NONE AND !(id IN $open)",
            $more,
            ";"
        )
    };
}

/// Ends what still depends on an owner in `$who` as they stop being one
/// (lowered, closed or erased; run after that is written). `$acting` are the
/// accounts that do it, and what is theirs stays.
///
/// - The codes they showed that nobody has used, and the keys they made for
///   others.
/// - Where another owner acts: everything that carries their mark, on every
///   account that is more than plain staff.
/// - Otherwise they leave by themselves, or the server or a directory lowers
///   them: the same, but only on an account whose password they still know.
///   What somebody chose or made since is theirs.
///
/// Then another owner has to be left who can get in, or the whole of it is
/// refused. `$mails` says whether the operator's mail server sends this
/// workspace's mail; a code sent there is a way in for everybody.
macro_rules! end_what_a_former_owner_holds {
    () => {
        concat!(
            "LET $former = <string> record::id($who);
             LET $sent_away = !($who IN $acting) AND 'owner' IN $acting.role;
             LET $spared = [];
             LET $whom = (SELECT VALUE id FROM app_user
                 WHERE id != $who AND !(id IN $acting) AND state != 'deleted'
                   AND (role != 'staff' OR array::len(added ?? []) > 0 OR delegation != NONE)
                   AND ($sent_away OR ",
            crate::identity::former_knows!(crate::identity::mark_before!("(password_hash ?? '')")),
            "));
             DELETE login_code WHERE used_at IS NONE AND { LET $saw = string::split(
                     array::last(string::split(<string> record::id(id), ':')), ',');
                 $former IN $saw OR ($sent_away AND ('~' + $former) IN $saw) }
                 AND !(user IN $acting)
                 AND (user.role != 'staff' OR array::len(user.added ?? []) > 0
                      OR user.delegation != NONE);
             UPDATE api_key SET revoked_at = time::now()
                 WHERE revoked_at = NONE AND user != $who AND !(user IN $acting) AND ",
            crate::identity::former_knows!(crate::identity::key_mark!()),
            ";",
            crate::identity::end_what_others_hold!(),
            crate::identity::wait_for_a_code!(" AND role != 'owner'"),
            "IF array::len(SELECT VALUE id FROM app_user
                     WHERE role = 'owner' AND state = 'active' AND id != $who AND ($mails = true
                         OR array::len(SELECT VALUE id FROM mail_server LIMIT 1) > 0 OR ",
            crate::identity::keeps_one_to_come_back!(),
            " OR ",
            crate::identity::is_signed_in!(),
            ") LIMIT 1) = 0
                 AND ((SELECT VALUE state FROM $who)[0] != 'deleted'
                      OR array::len(SELECT VALUE id FROM app_user
                             WHERE state IN ['invited', 'active'] LIMIT 1) > 0) {
                 THROW '{\"code\":\"identity.last_owner\",\"field\":\"role\"}'
             };"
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
             LET $whom = [$who];
             LET $former = NONE;
             LET $spared = [];",
            crate::identity::end_living_codes!(),
            "UPDATE session SET revoked_at = time::now()
                 WHERE user = $who AND revoked_at IS NONE;
             IF !($was = 'owner' OR $becomes = 'staff'
                  OR ($was = 'manager' AND $becomes != 'owner')) {",
            crate::identity::end_what_others_hold!(),
            "};
             LET $lost = $whom;",
            crate::identity::wait_for_a_code!(""),
        )
    };
}

pub(crate) use {
    end_living_codes, end_ways_in_of_the_old_role, end_what_a_former_owner_holds,
    end_what_others_hold, former_knows, has_a_passkey, is_living, is_signed_in, is_vouched_for,
    keeps_a_way_in, keeps_one_to_come_back, key_mark, mark_before, mark_ends, names_in,
    wait_for_a_code, who_else_knows,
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
            "SELECT ",
            keeps_a_way_in!(),
            " AS keeps, ",
            is_signed_in!(),
            " AS signed_in FROM type::record('app_user', $id);"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<WaysIn> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("identity.user_not_found"))
}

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

/// Whose work a picker of people is for: the record its screen is about, or
/// none where a new record is being written.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkOf {
    #[serde(default)]
    pub id: Option<String>,
}

/// [`people_for_work`] of one company: the record's, or with none the one
/// being worked in, where a new record goes. A workspace with one company
/// answers everybody, as `people_for_work` does.
pub async fn people_for_work_in(
    handle: &Handle,
    page: &Page,
    company: Option<&str>,
) -> Result<Listing<User>> {
    let company = company
        .map(str::to_string)
        .or_else(|| handle.company_scope().current);
    match company {
        Some(company) => people_for_work(&handle.only_in(&company)?, page).await,
        None => people_for_work(handle, page).await,
    }
}

/// True for a member of `$work_company`, and for anybody in a workspace with
/// one company, which keeps no membership (`companies_of`).
const OF_THE_WORK: &str = "(array::len(SELECT VALUE id FROM company LIMIT 2) < 2 \
     OR id IN (SELECT VALUE user FROM company_member \
         WHERE company = type::record('company', $work_company)))";

/// A person named by address or by id who may be given work of `company`: the
/// read of `get_user` and `get_by_id`, which answers a member of that company
/// alone. Somebody of another company is not found, as one who is not there.
pub async fn person_for_work(handle: &Handle, named: &str, company: &str) -> Result<User> {
    let named = named.trim();
    let mut response = if named.contains('@') {
        handle
            .conn()
            .query(format!(
                "SELECT {USER_FIELDS} FROM app_user
                 WHERE email = $email AND state != 'deleted' AND {OF_THE_WORK}"
            ))
            .bind(("email", normalise_email(named)))
    } else {
        handle
            .conn()
            .query(format!(
                "SELECT {USER_FIELDS} FROM type::record('app_user', $id)
                 WHERE state != 'deleted' AND {OF_THE_WORK}"
            ))
            .bind(("id", named.trim_start_matches("app_user:").to_string()))
    }
    .bind(("work_company", company.to_string()))
    .await
    .map_err(AppError::from)?;
    let found: Vec<User> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("identity.user_not_found"))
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
             LET $acting = [$who];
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
    let mut from = given_by(by);
    from["seen"] = serde_json::json!([
        seen(
            &target.id,
            &target.role,
            &target.state,
            &target.added,
            &target.delegation
        ),
        seen(
            &by.user,
            by.role.as_str(),
            "active",
            &by.added,
            &by.delegation
        ),
    ]);
    // The machine and an outside actor have no account to read again.
    let still = concat!(
        "FOR $one IN $from.seen {
             LET $now = (SELECT role, state, added ?? [] AS added, delegation.owner ?? '' AS lent
                 FROM type::record('app_user', $one.id))[0];
             IF $now != NONE AND ($now.role != $one.role OR $now.state != $one.state
                     OR $now.added != $one.added OR $now.lent != $one.lent) {
                 THROW '{\"code\":\"action.not_allowed\",\"status\":403}'
             };
         };",
        who_else_knows!()
    );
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

/// Who acts where no person does: the server's own command, a directory.
const NOBODY: &str = "nobody";

/// Close an account, or open it again.
///
/// Closing ends every session the person holds, in the same call: an account
/// that is closed while its owner is still signed in is not closed. The schema
/// refuses to close the last owner, as it refuses to demote them, and so does
/// this when no other owner could get in. The server does it, not a person.
pub async fn set_state(handle: &Handle, email: &str, state: UserState) -> Result<User> {
    set_state_by(handle, email, state, NOBODY).await
}

/// The same by `by`, whose own ways in stay.
pub(crate) async fn set_state_by(
    handle: &Handle,
    email: &str,
    state: UserState,
    by: &str,
) -> Result<User> {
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
             LET $acting = [type::record('app_user', $by)];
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
        .bind("by", by)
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
/// The server does it, not a person.
pub async fn set_role(handle: &Handle, email: &str, role: Role) -> Result<User> {
    set_role_by(handle, email, role, NOBODY).await
}

/// The same by `by`, whose own ways in stay.
pub(crate) async fn set_role_by(
    handle: &Handle,
    email: &str,
    role: Role,
    by: &str,
) -> Result<User> {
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
             LET $acting = [type::record('app_user', $by)];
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
        .bind("by", by)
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

/// Whether this owner may not step down, because nobody else could get in as
/// one: what [`end_what_a_former_owner_holds`] and the database's own rule refuse,
/// asked before a screen offers a role they would. Another owner whose
/// password this one still knows needs something else to come in with.
pub(crate) async fn is_the_last_owner(handle: &Handle, user: &User) -> Result<bool> {
    if user.role()? != Role::Owner {
        return Ok(false);
    }
    let mails = crate::mail_server::through(handle).await?.is_some();
    let left: Option<bool> = handle
        .conn()
        .query(concat!(
            "LET $former = $id;
             LET $spared = [];
             RETURN array::len(SELECT VALUE id FROM app_user
                 WHERE role = 'owner' AND state = 'active' AND id != type::record('app_user', $id)
                   AND ($mails OR ",
            is_vouched_for!(),
            " OR IF ",
            former_knows!(mark_before!("(password_hash ?? '')")),
            " { ",
            has_a_passkey!(concat!(
                "AND !",
                mark_ends!("('given:' + string::split(credential, '\"')[3])", "$spared")
            )),
            " } ELSE { password_hash != NONE OR ",
            has_a_passkey!(""),
            " OR ",
            is_signed_in!(),
            " }) LIMIT 1) > 0;"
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
            is_signed_in!(),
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
        "LET $lost = $whom;",
        wait_for_a_code!("")
    );
    let mut committed = handle
        .guarded(format!(
            "LET $who = type::record('app_user', $id);
             LET $whom = [$who];
             LET $former = NONE;
             LET $spared = (SELECT VALUE <string> record::id(id) FROM app_user
                 WHERE role = 'owner' AND state IN ['invited', 'active']);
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
