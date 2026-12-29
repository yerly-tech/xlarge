use super::opening::open_session;
use super::principal::lapse_if_due;
use super::users::get_by_id;
use super::*;

/// A session for an agent acting for a named person.
///
/// The agent is never an actor of its own: the entry in the audit chain names
/// the person, and `kind` says that an agent was holding the token. It carries
/// exactly the authority that person has and not a step more, which is the
/// whole reason an agent goes through the same action registry as a button.
///
/// This is the widest an agent will ever be. ADR 0013 narrows it in phase 6: a
/// grant is a named subset of one person's rights with a rate ceiling, and this
/// whole-authority session becomes the developer default rather than the only
/// shape.
pub async fn issue_agent_session(handle: &Handle, email: &str) -> Result<Grant> {
    let user = get_user(handle, email).await?;
    if !user.state()?.may_sign_in() {
        return Err(AppError::unauthorized("identity.disabled"));
    }
    open_session(handle, &user, "agent", false, None, None).await
}

/// How long a ticket for an event stream is good for. Long enough to open a
/// connection, short enough that one written down in a log is already useless.
pub const TICKET_SECONDS: i64 = 60;

/// A ticket for an event stream.
///
/// A browser's event stream cannot carry a header, so whatever it uses travels
/// in the address, and an address ends up in logs, in history and in whatever a
/// proxy keeps. A session token must never be that. This is a session of its
/// own: it lasts a minute, it is spent when it is used, and it may not be used
/// for anything but listening.
///
/// `opened_by` is the session, or the key (`key:<id>`), that asked for it:
/// the stream it opens lives only as long as that does
/// ([`stream_still_holds`]). A ticket that names none opens a stream that
/// ends at its first pulse.
pub async fn issue_stream_ticket(
    handle: &Handle,
    user_id: &str,
    opened_by: Option<&str>,
) -> Result<Grant> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {USER_FIELDS} FROM type::record('app_user', $id)"
        ))
        .bind(("id", user_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let user: Option<User> = response.take(0).map_err(AppError::from)?;
    let user = user.ok_or_else(|| AppError::unauthorized("identity.no_session"))?;

    let token = random_token();
    let expires_at = Utc::now() + Duration::seconds(TICKET_SECONDS);
    handle
        .conn()
        .query(
            "CREATE type::record('session', $id) SET
                 token_hash = $hash, user = type::record('app_user', $user),
                 kind = 'stream', expires_at = $expires, opened_by = $by ?? NONE",
        )
        .bind(("id", crate::ids::new_id()))
        .bind(("hash", digest(&token)))
        .bind(("user", user.id.clone()))
        .bind(("expires", expires_at))
        .bind(("by", opened_by.map(str::to_string)))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;

    Ok(Grant {
        token,
        expires_at,
        user,
    })
}

/// Spend a ticket for an event stream, and say whose it was.
///
/// One statement both checks and spends it, so two requests presenting the
/// same ticket cannot both be let in: the second finds it already spent. A
/// ticket that is not a stream ticket, has expired, or was spent before is
/// refused exactly like a ticket nobody ever issued.
pub async fn spend_ticket(handle: &Handle, raw_ticket: &str) -> Result<Principal> {
    let mut response = handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE token_hash = $hash AND kind = 'stream'
               AND revoked_at IS NONE AND expires_at > time::now()
             RETURN record::id(id) AS id, subject,
                    IF user = NONE THEN NONE ELSE record::id(user) END AS user",
        )
        .bind(("hash", digest(raw_ticket)))
        .await
        .map_err(|err| {
            // Two presentations of one ticket racing each other: the database
            // lets one through and refuses the other, and the other is simply
            // not let in.
            tracing::warn!(
                kind = err.kind_str(),
                code = %crate::error::map_database_error(&err).code,
                "a ticket could not be spent"
            );
            AppError::unauthorized("identity.no_session")
        })?;
    let spent: Vec<serde_json::Value> = response
        .take(0)
        .map_err(|_| AppError::unauthorized("identity.no_session"))?;
    let Some(row) = spent.into_iter().next() else {
        return Err(AppError::unauthorized("identity.no_session"));
    };
    // A guest's ticket names their pass, which must still be good: a table
    // closed between the ticket and the stream lets nobody in.
    if let Some(pass) = string_at(&row, "subject").strip_prefix(GUEST_TICKET) {
        let record = live_guest_pass(handle, pass)
            .await?
            .ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
        return Ok(Principal::guest(pass, &record));
    }

    let user = get_by_id(handle, &string_at(&row, "user"))
        .await
        .map_err(|_| AppError::unauthorized("identity.no_session"))?;
    if user.state()? == UserState::Disabled {
        return Err(AppError::unauthorized("identity.no_session"));
    }
    let user = lapse_if_due(handle, user).await?;
    let (added, delegation) = carried(&user);
    Ok(Principal {
        user: user.id,
        email: user.email,
        role: user.role.parse()?,
        session: Some(string_at(&row, "id")),
        kind: "stream".into(),
        portal: None,
        guest: None,
        lendings: Vec::new(),
        connector: None,
        modules: user.modules,
        added,
        delegation,
        view_only: false,
        script_grants: None,
    })
}

/// Whether the authority a stream was opened with still holds:
/// the very session that opened it, read as a request on it
/// would be read, and not whichever session its person still holds elsewhere.
/// A ticket was spent on the way in, so a stream opened with one is held by
/// the session or key that asked for the ticket. A key holds while it is
/// neither revoked nor past its end. A session holds while it is not ended,
/// not past its end, not opened by a passkey since revoked, and — for a
/// person's session — not one a workspace that now requires the second step
/// refuses because it never took it (spec 035).
pub async fn stream_still_holds(handle: &Handle, opened_with: Option<&str>) -> Result<()> {
    let refused = || AppError::unauthorized("identity.no_session");
    let mut held = opened_with.ok_or_else(refused)?.to_string();
    if !held.starts_with(crate::apikeys::KIND) {
        let mut response = handle
            .conn()
            .query("SELECT kind, opened_by FROM type::record('session', $id)")
            .bind(("id", held.clone()))
            .await
            .map_err(AppError::from)?;
        let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
        let row = row.ok_or_else(refused)?;
        if string_at(&row, "kind") == "stream" {
            held = string_at(&row, "opened_by");
        }
    }
    if let Some(key) = held.strip_prefix(crate::apikeys::KIND) {
        let mut response = handle
            .conn()
            .query(concat!(
                "SELECT VALUE ",
                crate::apikeys::is_live!(),
                " FROM type::record('api_key', $id)",
            ))
            .bind(("id", key.to_string()))
            .await
            .map_err(AppError::from)?;
        let live: Option<bool> = response.take(0).map_err(AppError::from)?;
        return match live {
            Some(true) => Ok(()),
            _ => Err(AppError::unauthorized("apikeys.not_live")),
        };
    }
    if held.is_empty() {
        return Err(refused());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT kind, stepped ?? false AS stepped,
                    type::record('second_step_setting', 'the').required ?? false AS required
             FROM type::record('session', $id)
             WHERE revoked_at IS NONE AND expires_at > time::now()
               AND (passkey = NONE OR passkey.revoked_at IS NONE)",
        )
        .bind(("id", held))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(refused)?;
    match string_at(&row, "kind").as_str() {
        "person" if row["required"] == true && row["stepped"] != true => {
            Err(AppError::unauthorized("identity.second_step_required"))
        }
        "person" | "agent" => Ok(()),
        _ => Err(refused()),
    }
}

/// Turn a token into a principal, or refuse.
///
/// This is the only way a `Principal` comes into existence from a request, and
/// it is where a token that has expired, been revoked, or belongs to a disabled
/// person stops being useful.
pub async fn authenticate(handle: &Handle, raw_token: &str) -> Result<Principal> {
    authenticate_from(handle, raw_token, None).await
}

/// `authenticate`, for a way in that reads a bearer token itself: a ticket
/// for listening and a connector's access token are refused as no session
/// (`Principal::refuse_unless_a_session`), as the door refuses them.
pub async fn authenticate_session(handle: &Handle, raw_token: &str) -> Result<Principal> {
    let principal = authenticate(handle, raw_token).await?;
    principal.refuse_unless_a_session()?;
    Ok(principal)
}

/// `authenticate`, from a device the door named (spec 037): written on the
/// session the first time it is used, and never again.
pub async fn authenticate_from(
    handle: &Handle,
    raw_token: &str,
    device: Option<&str>,
) -> Result<Principal> {
    // An API key is no session: it names its person, and their role is read
    // now, at each use (spec 023).
    if raw_token.starts_with(crate::apikeys::PREFIX) {
        return crate::apikeys::authenticate(handle, raw_token).await;
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, kind, subject, stepped ?? false AS stepped,
                    view_only ?? false AS view_only,
                    IF user = NONE THEN NONE ELSE record::id(user) END AS user,
                    type::record('second_step_setting', 'the').required ?? false AS required
             FROM session
             WHERE token_hash = $hash AND revoked_at IS NONE AND expires_at > time::now()
               AND (passkey = NONE OR passkey.revoked_at IS NONE)
             ORDER BY id LIMIT 1",
        )
        .bind(("hash", digest(raw_token)))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::unauthorized("identity.no_session"))?;

    let session = string_at(&row, "id");
    let user_id = string_at(&row, "user");
    let kind = string_at(&row, "kind");
    // An agent's session issued to a connector names it (spec 036): the
    // agent holds the lendings the person chose when they agreed, read again
    // here at every request, so a connector ended stops at its next call.
    let connected = match string_at(&row, "subject").strip_prefix("connector:") {
        Some(connector) if kind == "agent" => {
            Some(crate::connector::held(handle, connector, &user_id).await?)
        }
        _ => None,
    };

    // A sign-in waiting for its second step can take that step and nothing
    // else (spec 031): the door answers it, never an action.
    if kind == "waiting" {
        return Err(AppError::unauthorized("identity.second_step_needed"));
    }

    // A workspace that requires the second step reads no person's session
    // that a code from their app did not open or confirm (spec 035). Asked at
    // every request rather than by ending sessions when the owner turns it
    // on: a sign-in that read the old answer a moment before the owner's
    // switch, or a person turning their app off in that moment, still meets
    // it at their next request, whatever came first.
    if kind == "person" && row["required"] == true && row["stepped"] != true {
        return Err(AppError::unauthorized("identity.second_step_required"));
    }

    // A customer following a link: no account, one subject, and the portal's
    // actions only — the registry is what holds that line.
    if kind == "portal" {
        let subject = string_at(&row, "subject");
        if subject.is_empty() {
            return Err(AppError::unauthorized("identity.no_session"));
        }
        return Ok(Principal {
            user: format!("portal:{subject}"),
            email: "portal".into(),
            role: Role::Staff,
            session: Some(session),
            kind,
            portal: Some(subject),
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: None,
            added: None,
            delegation: None,
            view_only: false,
            script_grants: None,
        });
    }

    // A guest at a table (spec 032): no account, one record, and the
    // `.guest` actions only, each handed that record by the registry.
    if kind == "guest" {
        let record = string_at(&row, "subject");
        if record.is_empty() {
            return Err(AppError::unauthorized("identity.no_session"));
        }
        return Ok(Principal::guest(&session, &record));
    }

    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {USER_FIELDS} FROM type::record('app_user', $id)"
        ))
        .bind(("id", user_id.clone()))
        .await
        .map_err(AppError::from)?;
    let user: Option<User> = response.take(0).map_err(AppError::from)?;
    let user = user.ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
    if user.state()? == UserState::Disabled {
        return Err(AppError::unauthorized("identity.disabled"));
    }
    let user = lapse_if_due(handle, user).await?;

    // A quiet person session ends when the workspace said it should, and the
    // person signs in again (spec 178). Checked before the touch, which would
    // otherwise mark a locked session as just used.
    if kind == "person" && crate::password::lock_if_idle(handle, &session).await? {
        return Err(AppError::unauthorized("identity.idle_locked"));
    }

    // Best-effort, and guarded so that a busy session is not a write per
    // request. A failure here never fails the request it belongs to.
    let touch = handle
        .conn()
        .query(
            "UPDATE type::record('session', $id) SET last_used_at = time::now(),
                 device = device ?? ($device ?? NONE)
             WHERE last_used_at IS NONE OR last_used_at < time::now() - 10m
                   OR (device = NONE AND ($device ?? NONE) != NONE)",
        )
        .bind(("id", session.clone()))
        .bind(("device", device.map(str::to_string)))
        .await
        .and_then(|response| response.check());
    if let Err(err) = touch {
        tracing::warn!(
            kind = err.kind_str(),
            code = %crate::error::map_database_error(&err).code,
            "could not record when a session was last used"
        );
    }

    // A device this account has not used is mailed once, when the workspace
    // asked (spec 178). A failure here never fails the request it belongs to.
    if kind == "person"
        && let Some(device) = device
        && let Err(err) = crate::password::note_new_device(handle, &user, device).await
    {
        tracing::warn!(
            code = %err.code,
            "could not record a sign-in from a device"
        );
    }

    let (added, delegation) = carried(&user);
    let mut principal = Principal {
        user: user.id,
        email: user.email,
        role: user.role.parse()?,
        session: Some(session),
        kind,
        portal: None,
        guest: None,
        lendings: Vec::new(),
        connector: None,
        modules: user.modules,
        added,
        delegation,
        // Only an owner's own session looks without changing.
        view_only: row["view_only"] == true && user.role == "owner",
        script_grants: None,
    };
    if let Some(holding) = connected {
        holding.narrow(&mut principal)?;
        principal.connector = Some(holding.id);
        principal.lendings = holding.lent;
    }
    Ok(principal)
}

/// How long a portal session lives: a customer's visit, not a working week.
pub const PORTAL_SESSION_HOURS: i64 = 8;

/// Open a portal session for one subject — a customer, named by the module
/// that issued the link it came from, in the handle's current company. The raw
/// token is returned once and never stored.
pub async fn open_portal_session(
    handle: &Handle,
    subject: &str,
) -> Result<(String, DateTime<Utc>)> {
    let company = crate::company::write_company(handle, None)?;
    open_portal_session_in(handle, subject, &company).await
}

/// Open a portal session for one subject in the company its link belongs to.
/// The link chose the company this session may read; the raw token is
/// returned once and never stored.
pub async fn open_portal_session_in(
    handle: &Handle,
    subject: &str,
    company: &str,
) -> Result<(String, DateTime<Utc>)> {
    let company = crate::company::write_company(handle, Some(company))?;
    let token = random_token();
    let expires_at = Utc::now() + Duration::hours(PORTAL_SESSION_HOURS);
    handle
        .conn()
        .query(
            "CREATE type::record('session', $id) SET
                 token_hash = $hash, kind = 'portal', subject = $subject,
                 current_company = type::record('company', $company), expires_at = $expires",
        )
        .bind(("id", crate::ids::new_id()))
        .bind(("hash", digest(&token)))
        .bind(("subject", subject.to_string()))
        .bind(("company", company))
        .bind(("expires", expires_at))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    tracing::info!(subject, "a portal session opened");
    Ok((token, expires_at))
}

/// End every portal session one subject holds: its link was withdrawn, and
/// whoever opened it does not keep reading.
pub async fn end_portal_sessions(handle: &Handle, subject: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE kind = 'portal' AND subject = $subject AND revoked_at IS NONE",
        )
        .bind(("subject", subject.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// End the portal sessions one subject holds in one company: that company's
/// link was withdrawn, and the same person's link in another company stays.
pub async fn end_portal_sessions_in(handle: &Handle, subject: &str, company: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE kind = 'portal' AND subject = $subject AND revoked_at IS NONE
               AND (current_company ?? type::record('company', 'the'))
                   = type::record('company', $company)",
        )
        .bind(("subject", subject.to_string()))
        .bind(("company", company.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// End every portal session in the workspace. A schema migration that gives
/// links a company cannot give an old session one, so it ends them all.
pub async fn end_all_portal_sessions(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE kind = 'portal' AND revoked_at IS NONE",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// The longest a guest's pass may live (spec 032): an evening at a table.
pub const MOST_GUEST_HOURS: i64 = 12;

/// What a guest's stream ticket names its pass with.
const GUEST_TICKET: &str = "guest:";

/// A guest's pass, as the product hands it to the guest's phone. The token
/// is returned once and never stored.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestPass {
    pub token: String,
    /// The pass's own id: what the chain names the guest by, with the record.
    pub pass: String,
    pub record: String,
    pub expires_at: DateTime<Utc>,
}

/// Open a pass for one record — a table's open session — for a guest the
/// product has let in (spec 032), having checked what they brought, the
/// table's code, in a door action of its own. It lives `lasts`, never more
/// than `MOST_GUEST_HOURS`, and ends at once when the product ends its
/// record's passes (`end_guest_passes`).
pub async fn open_guest_pass(handle: &Handle, record: &str, lasts: Duration) -> Result<GuestPass> {
    if record.trim().is_empty() {
        return Err(AppError::new("guest.needs_a_record"));
    }
    if lasts <= Duration::zero() || lasts > Duration::hours(MOST_GUEST_HOURS) {
        return Err(AppError::new("guest.too_long").with("most", MOST_GUEST_HOURS));
    }
    let token = random_token();
    let pass = crate::ids::new_id();
    let expires_at = Utc::now() + lasts;
    handle
        .conn()
        .query(
            "CREATE type::record('session', $id) SET
                 token_hash = $hash, kind = 'guest', subject = $record,
                 expires_at = $expires",
        )
        .bind(("id", pass.clone()))
        .bind(("hash", digest(&token)))
        .bind(("record", record.to_string()))
        .bind(("expires", expires_at))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    tracing::info!(pass, record, "a guest pass opened");
    Ok(GuestPass {
        token,
        pass,
        record: record.to_string(),
        expires_at,
    })
}

/// End every pass for one record: the table was closed, and nobody at it goes
/// on reading or adding (spec 032). A stream a pass holds closes at the door's
/// next pulse. Answers how many were ended; one that had expired already was
/// over before, and is not counted.
pub async fn end_guest_passes(handle: &Handle, record: &str) -> Result<usize> {
    let mut response = handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE kind = 'guest' AND subject = $record AND revoked_at IS NONE
                   AND expires_at > time::now()
             RETURN VALUE record::id(id)",
        )
        .bind(("record", record.to_string()))
        .await
        .map_err(AppError::from)?;
    let ended: Vec<String> = response.take(0).map_err(AppError::from)?;
    tracing::info!(record, passes = ended.len(), "guest passes ended");
    Ok(ended.len())
}

/// The record a guest's pass is for, while the pass is good: not ended, not
/// expired. What an open stream asks at every pulse.
pub async fn live_guest_pass(handle: &Handle, pass: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE subject FROM type::record('session', $id)
             WHERE kind = 'guest' AND revoked_at IS NONE AND expires_at > time::now()",
        )
        .bind(("id", pass.to_string()))
        .await
        .map_err(AppError::from)?;
    let record: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(record.into_iter().next().flatten())
}

/// A ticket for a guest's event stream, bound to their pass (spec 032): a
/// minute long and spent when used, as a person's is, and good only while the
/// pass is.
pub async fn issue_guest_stream_ticket(
    handle: &Handle,
    pass: &str,
) -> Result<(String, DateTime<Utc>)> {
    let token = random_token();
    let expires_at = Utc::now() + Duration::seconds(TICKET_SECONDS);
    handle
        .conn()
        .query(
            "CREATE type::record('session', $id) SET
                 token_hash = $hash, kind = 'stream', subject = $subject,
                 expires_at = $expires",
        )
        .bind(("id", crate::ids::new_id()))
        .bind(("hash", digest(&token)))
        .bind(("subject", format!("{GUEST_TICKET}{pass}")))
        .bind(("expires", expires_at))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok((token, expires_at))
}

/// A secret for a link, and the digest that is kept of it: what a module
/// issuing a link stores, and never the secret itself.
pub fn new_link_secret() -> (String, String) {
    let secret = random_token();
    let kept = digest(&secret);
    (secret, kept)
}

/// The digest of a secret someone brought back, to look up what was kept.
pub fn digest_of(secret: &str) -> String {
    digest(secret)
}

/// End one session, by its token. Signing out is not a role-checked action: a
/// token can always end itself.
pub async fn revoke_token(handle: &Handle, raw_token: &str) -> Result<()> {
    handle
        .conn()
        .query("UPDATE session SET revoked_at = time::now() WHERE token_hash = $hash AND revoked_at IS NONE")
        .bind(("hash", digest(raw_token)))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// End every session of one person. Used by a password change, a role change,
/// and by the person themselves.
pub async fn revoke_all(handle: &Handle, user_id: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE user = type::record('app_user', $user) AND revoked_at IS NONE",
        )
        .bind(("user", user_id.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// One of a person's own sessions ended, by its id; another person's, or one
/// already ended, is not theirs to end (spec 037).
pub async fn end_own_session(handle: &Handle, user_id: &str, session: &str) -> Result<()> {
    let ended: Option<bool> = handle
        .guarded(
            "RETURN array::len(UPDATE type::record('session', $id) SET revoked_at = time::now()
                 WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
                 RETURN VALUE id) > 0",
        )
        .bind("id", session.to_string())
        .bind("user", user_id.to_string())
        .run()
        .await?
        .answer()?;
    if ended != Some(true) {
        return Err(AppError::not_found("auth.no_such_session").on_field("id"));
    }
    Ok(())
}

/// Every session of a person ended but the one asking (spec 037): "sign out
/// everywhere else" never signs out the person who pressed it.
pub async fn end_other_sessions(handle: &Handle, user_id: &str, keep: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE session SET revoked_at = time::now()
             WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
                   AND id != type::record('session', $keep)",
        )
        .bind(("user", user_id.to_string()))
        .bind(("keep", keep.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// Every session in the workspace ended, whoever holds it: before a backup is
/// put back over it, and in what was put back.
pub async fn end_every_session(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query("UPDATE session SET revoked_at = time::now() WHERE revoked_at IS NONE")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// The sessions one person holds, newest first. Never their tokens.
pub async fn sessions_of(handle: &Handle, user_id: &str) -> Result<Vec<SessionRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {SESSION_FIELDS} FROM session
             WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
                   AND kind != 'waiting'
             ORDER BY created_at DESC"
        ))
        .bind(("user", user_id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// How many people may sign in here, and when anybody last did (spec 085):
/// what the company door's list of sign-ups says of a workspace, with no name
/// and no address. A person's session counts, by when it was opened or last
/// used, whichever is later; a waiting step does not.
pub async fn people_and_last_sign_in(handle: &Handle) -> Result<(i64, Option<DateTime<Utc>>)> {
    let mut response = handle
        .conn()
        .query(
            "RETURN count(SELECT VALUE id FROM app_user WHERE state = 'active');
             RETURN array::max(SELECT VALUE (last_used_at ?? created_at) FROM session
                 WHERE user != NONE AND kind = 'person');",
        )
        .await
        .map_err(AppError::from)?;
    let people: Option<i64> = response.take(0).map_err(AppError::from)?;
    let last: Option<DateTime<Utc>> = response.take(1).map_err(AppError::from)?;
    Ok((people.unwrap_or(0), last))
}
