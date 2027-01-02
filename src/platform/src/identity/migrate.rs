use super::companies::define_company_access;
use super::*;

/// The fields whose old rows the passes in [`migrate`] give a company after the
/// schema (`files::assign_companies`, `approval::assign_companies`). They
/// find those rows by `company = NONE`, so the default fill leaves them, on an
/// upgrade and on a restore alike.
const ASSIGNED_BELOW: [(&str, &str); 2] =
    [("attachment", "company"), ("approval_request", "company")];

/// Bring a tenant database's identity tables up to date. Idempotent.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    // A workspace being born starts on simple (spec 153). One that already
    // carried identity — an upgrade, or a restore that put the version row
    // back first — is left with no default row, and no row is advanced, so
    // shipping this does not flip a menu anybody already uses.
    let previous = crate::schema::migration_version(handle, "identity", SCHEMA_VERSION).await?;
    let born = previous.is_none();
    // Version 87: a session remembers when it last proved it is still the
    // person — a password or an app code — and a sensitive act more than ten
    // minutes later asks again (spec 178, task 3).
    //
    // Version 86: an import job names the workbook sheet it read, when one
    // was named, so a later step reads the same sheet (spec 178, task 2).
    //
    // Version 57: the short tour (spec 153). A workspace being born has
    // nobody to mark. One that already had people is marked below, after the
    // tables exist, so they are not interrupted. A person invited afterwards
    // has no row.
    //
    // Version 56: the screens one person starred (spec 153).
    //
    // Version 55: how many times a person opened each screen (spec 153). One
    // number, not a log of when. Erasure deletes those rows with the account.
    //
    // Version 54: the starting menu and a person's own choice of it (spec 153).
    //
    // Version 53: the chain names who a delegation was held for (spec 149).
    // `acting_for` is an account id or none, hashed only when present, the way
    // `lending` is. Rows written before carry none.
    //
    // Version 52: an account carries permissions added on top of the role, and
    // one delegation on a manager (spec 149). Both are option and may stay
    // empty. A role change off manager clears the delegation in the same write.
    //
    // Version 51: the leak guard's refusals (spec 148, part H): which kind of
    // value was found, which tool when it was a tool's, and the day. Shape
    // only, never the value.
    //
    // Version 50: the company model's counts (spec 148): asks, tokens each
    // way and refusals by a limit, a workspace a day. Shape only.
    //
    // Version 49: a session written before `view_only` existed, and an
    // account written before `trying` existed, hold NONE. A bool or an int
    // cannot be NONE, so any later update of the row was refused (the company
    // console, 2026-10-23). The upgrade fills both. The other fields added to
    // session, app_user and tenant after the first schema are option and may
    // stay empty.
    //
    // Version 48: a script claims an event before it runs, so a second
    // delivery does not run it again (spec 135).
    //
    // Version 47: a script draft's digest is rewritten when its text or its
    // grants change, so the field is not readonly (spec 135).
    //
    // Version 46: a workspace's own scripts (spec 135).
    //
    // Version 42: an owner's session may look without changing, and the owner
    // may leave a note on a module's screens (spec 131).
    //
    // Version 40: how many of an account's passwords are being compared at
    // once, counted before each compare (spec 080).
    //
    // Version 39: a secret being set up is kept with the session that showed
    // it, and the account's unconfirmed one removed (spec 080).
    //
    // Version 37: the links a workspace handed out, kept by their digests
    // (spec 076).
    //
    // Version 36: a mail says who it is for, so erasing them clears its
    // address (spec 076).
    //
    // Version 35: a mail server the owner entered for the workspace, its
    // password sealed apart (spec 076).
    //
    // Version 34: outgoing mail (spec 076) — the outbox, the addresses held
    // back, and the hour's and the month's counts.
    //
    // Version 33: a notice says who sent it (spec 075), when a person's act
    // raised it, so their Messages can list it.
    //
    // Version 32: report requests (spec 038) — what somebody asked for, kept
    // in their words, and how a leader answered it.
    //
    // Version 31: single sign-on (spec 074) — the workspace's provider, its
    // secret sealed apart, a sign-in on its way to the provider and back, and
    // an account's binding to the provider's subject.
    //
    // Version 30: a person's own second step and the owner's requirement of
    // it, and whether a session was opened by the step (spec 035).
    //
    // Version 29: a workspace as a connector for agents outside — the owner's
    // switch, the programs that registered, the requests for consent, the
    // connectors, their codes and refresh tokens, and the connector an entry
    // of the chain was made through (spec 036, ADR 0035).
    //
    // Version 28: a person's conversations with the team, and what the team
    // answered (spec 036).
    //
    // Version 27: a person's slot for each set they lend, through which every
    // lending of it is written, so two at once do not make two (spec 033).
    //
    // Version 26: a person's rights lent to an agent, the calls each lending
    // spent an hour, and the lending an entry of the chain was made under
    // (spec 033).
    //
    // Version 25: the model a workspace's agent talks to, and its key kept
    // apart (spec 033).
    //
    // Version 24: the door's counts keyed by an HMAC under the server's secret
    // and the day, kept a quarter of an hour, and the ones keyed by a plain
    // digest removed (yerly, 2026-10-05).
    //
    // Version 23: strangers, guests and following a record (spec 032) — every
    // call of a stranger or a guest counted per caller, a guest's pass, and a
    // write's retry key.
    //
    // Version 22: the second step (spec 031) — an account's authenticator app,
    // sealed, kept until the operator takes it away, and a sign-in that waits
    // for its code and counts the wrong ones.
    //
    // Version 21: erasure (spec 030) — its log, kept three years and never
    // changed, the counter that numbers it, the years a workspace keeps each
    // kind of person, and a file an erasure marked.
    //
    // Version 20: `fn::who`, an account's address read when a row naming the
    // account is read; the chain names an account alone (spec 029).
    //
    // Version 17: webhooks, their endpoints and deliveries (spec 023).
    //
    // Version 16: money as a document works it out, for a module's rules and
    // alerts about what is owed (spec 026).
    //
    // Version 15: an account its person deleted, and the last owner who is
    // alone may delete theirs (spec 014).
    //
    // Version 14: a code for an address with no account yet, and the
    // workspace's key for the pseudonym that stands in the chain where an
    // address was typed (spec 014).
    //
    // Version 13: an approval tier carries the version it was read at, and a
    // tier written before that takes its first (spec 009): the owner changes
    // tiers on a screen now.
    //
    // Version 8: a portal session — a customer's, held by whoever has the link,
    // with no account behind it and one subject it may read.
    //
    // Version 7: a step is decided by somebody senior enough, checked by the
    // database rather than by one Rust function the previous system had.
    //
    // Version 6: the approval primitive — a request whose asker is never null,
    // and the rule that stops them deciding it, in the schema rather than in a
    // handler that can be gone round.
    //
    // Version 5: an event carries a lease while it is being delivered, so two
    // drains cannot both deliver it. `events.drain` is a registered action, so
    // a second drain needs no second server.
    //
    // Version 4: the event outbox is defined here, with the other
    // infrastructure tables, instead of being created lazily by the first call
    // that used it. A module writing an event inside its own transaction —
    // which the contract tells it to do — created `_outbox` implicitly on a
    // workspace that had never published, and an implicitly created table is
    // schemaless: `FLEXIBLE` is illegal on one, so every later outbox call
    // failed for good. `OVERWRITE` means bumping this number also repairs a
    // database that already has the schemaless one.
    //
    // Version 3: stream tickets became a kind of session, an alert rule's query
    // may no longer contain a semicolon, and every definition became OVERWRITE.
    //
    // That last change is the one that matters. Written with IF NOT EXISTS, a
    // changed definition never reached a database that already had the old
    // one, so bumping this number re-applied a file that changed nothing. The
    // audit found a database at version 2 that refused every stream ticket for
    // exactly that reason. With OVERWRITE the file is the truth, and this number
    // is what tells a database to read it again.
    // Include the list in the fingerprint so a new platform app reaches
    // existing databases even when the surrounding schema stays the same.
    let schema = SCHEMA.replace(
        "/* PLATFORM */ []",
        &serde_json::json!(crate::entitlement::PLATFORM.as_slice()).to_string(),
    );
    let applied =
        crate::schema::apply_leaving(handle, "identity", SCHEMA_VERSION, &schema, &ASSIGNED_BELOW)
            .await?;
    // Every workspace, including one that already held records, has one
    // company (spec 189). A second call finds it and writes nothing.
    ensure_default_company(handle).await?;
    // The company session's access method. A takeout carries no DEFINE ACCESS,
    // so this is what puts it back on a restored workspace too (spec 189).
    define_company_access(handle).await?;
    // Every workspace, including one that already had these tables, starts
    // with the five common types. A second call finds them and writes nothing.
    crate::activities::ensure_types(handle).await?;
    // Only the process whose apply wrote the schema seeds a newborn workspace.
    // If two processes did one at the same moment, the second saw `previous` as
    // none before the first wrote the version row, and its apply then finds the
    // work done: the workspace is not new to it as well.
    if born && applied {
        crate::simple::born(handle).await?;
    }
    if previous.is_some_and(|version| version < crate::simple::TOUR_VERSION) {
        crate::simple::mark_tours_seen(handle).await?;
    }
    if previous.is_some_and(|version| version < ATTACHMENT_COMPANY_VERSION) {
        crate::files::assign_companies(handle).await?;
    }
    if previous.is_some_and(|version| version < APPROVAL_COMPANY_VERSION) {
        crate::approval::assign_companies(handle).await?;
    }
    // New imports already carry their askers. Only an upgrade or restore
    // needs to follow old links, including after a stop after definitions.
    crate::schema::finish_upgrade(
        handle,
        "identity",
        SCHEMA_VERSION,
        super::ancestry::recover(handle),
    )
    .await?;
    // The figures mail, once a day. A workspace that already has the job
    // keeps when it is next due.
    crate::digest::prepare(handle).await?;
    Ok(applied)
}

/// A takeout's rows go back under `OPTION IMPORT`, which skips the field
/// checks. Every account is written again here, as this build's rules see it,
/// before the workspace opens: one they refuse stops the restore. The write is
/// cancelled even when it passes, so each account keeps its own `updated_at`.
pub async fn check_restored_users(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query("BEGIN; UPDATE app_user RETURN NONE; CANCEL;")
        .await
        .map_err(AppError::from)?;
    // A statement that passed is reported as cancelled by the CANCEL; only
    // another error is a refusal.
    let refused: std::collections::HashMap<usize, surrealdb::Error> = response
        .take_errors()
        .into_iter()
        .filter(|(_, err)| err.query_details() != Some(&surrealdb::types::QueryError::Cancelled))
        .collect();
    if refused.is_empty() {
        Ok(())
    } else {
        Err(crate::db::first_real_error(refused))
    }
}

/// Invite someone. Safe to run twice: an e-mail already here is returned as it
/// is, so seeding a tenant's first owner is not a one-shot command.
pub async fn create_user(handle: &Handle, input: NewUser) -> Result<User> {
    create_or_find(handle, input).await.map(|(user, _)| user)
}

/// Only the call that actually created the account may hand over a code.
pub(crate) async fn create_or_find(handle: &Handle, input: NewUser) -> Result<(User, bool)> {
    let email = normalise_email(&input.email);
    if let Some(existing) = find_by_email(handle, &email).await? {
        return Ok((existing, false));
    }

    let hash = match input.password.as_deref() {
        Some(password) => Some(hash_password(password)?),
        None => None,
    };
    let state = if hash.is_some() { "active" } else { "invited" };
    let id = crate::ids::new_id();

    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('app_user', $id) SET
                 email = $email, name = $name, role = $role,
                 state = $state, password_hash = $hash
             RETURN {USER_FIELDS}"
        ))
        .bind(("id", id))
        .bind(("email", email))
        .bind(("name", input.name.trim().to_string()))
        .bind(("role", input.role.as_str().to_string()))
        .bind(("state", state.to_string()))
        .bind(("hash", hash))
        .await
        .map_err(AppError::from)?;
    let row: Option<User> = response.take(0).map_err(AppError::from)?;
    row.map(|user| (user, true))
        .ok_or_else(|| AppError::internal("identity.not_created"))
}
