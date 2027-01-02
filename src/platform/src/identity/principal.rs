use super::users::get_by_id;
use super::*;

/// The kind of a principal drawing a person's scheduled report (spec 133).
pub const SCHEDULED: &str = "scheduled";

/// The kind of the operator at the server's own command line. Not a person
/// at a keyboard, so it cannot answer a step-up prompt; not the machine's
/// own work either, so the chain names it separately.
pub const OPERATOR: &str = "operator";

/// Who is making this request. Built by authenticating a token, never by hand,
/// which is why the fields are readable but the type is not constructible from
/// the outside except through `system` and the command line operator.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    pub user: String,
    pub email: String,
    pub role: Role,
    /// The session this request arrived on, or `None` for the machine itself.
    pub session: Option<String>,
    pub kind: String,
    /// For a customer's portal session, the one customer it may read — and
    /// the registry lets it call nothing but the portal's own actions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portal: Option<String>,
    /// For a guest's pass (spec 032), the one record it is for — a table's
    /// open session — and the registry lets it call nothing but `.guest`
    /// actions, each handed that record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guest: Option<String>,
    /// For an agent acting under a person's lendings (spec 033, ADR 0013;
    /// spec 211: a connector holds one to read and one per module it may
    /// write): the registry lets it call the actions one of the lent sets
    /// names and nothing else, spends that lending, and the chain names it.
    /// Empty for everybody who is not an agent under a lending.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lendings: Vec<crate::lending::Lent>,
    /// For an agent that reached this workspace from outside through a
    /// connector (spec 036), the connector: it answers at the connector's own
    /// door and nowhere else, and the chain names it beside the lending.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connector: Option<String>,
    /// The modules this person is narrowed to (spec 037), read with their role
    /// at every request, so a narrowing holds from the next call of every
    /// session and stream they already have open. None reaches every module
    /// the workspace has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modules: Option<Vec<String>>,
    /// Permissions added on top of the role (spec 149), read with the role at
    /// every request. None is an empty list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<Vec<String>>,
    /// A delegation this account holds (spec 149), copied only while it holds.
    /// A machine, a guest, a portal session, a script and a scheduled read
    /// carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<Delegation>,
    /// The owner looking without changing (spec 131): a mark on this session,
    /// under which the registry refuses every write but switching back, and
    /// the screens draw none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub view_only: bool,
    /// A workspace script running (spec 135): the actions this version was
    /// granted, and nothing else. The registry lets it call those names and
    /// skips the role check, so a grant is not the owner's powers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_grants: Option<Vec<String>>,
}

impl Principal {
    /// A pass or portal subject must never travel to a subscriber or card.
    pub(crate) fn trigger(&self) -> Option<String> {
        match self.kind.as_str() {
            "portal" => Some("portal:".into()),
            "guest" => Some("guest:".into()),
            "public" => Some("public".into()),
            _ => self.account().map(str::to_owned),
        }
    }

    pub(crate) fn account(&self) -> Option<&str> {
        (self.is_person()
            || self.is_agent()
            || matches!(self.kind.as_str(), "stream" | "automation")
            || self.kind.starts_with("key:"))
        .then_some(self.user.as_str())
    }

    /// The machine acting on its own behalf: migrations, scheduled jobs and
    /// sign-up. Named in the audit trail exactly like this, so that work nobody
    /// asked for is never attributed to a person who was merely nearby. The
    /// command line has its own kind, `operator`.
    pub fn system() -> Self {
        Self {
            user: "system".into(),
            email: "system@localhost".into(),
            role: Role::Owner,
            session: None,
            kind: "system".into(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: None,
            added: None,
            delegation: None,
            view_only: false,
            script_grants: None,
        }
    }

    /// The operator at the server's own command line: the person who typed an
    /// admin command, acting with the machine's authority and no session. Only
    /// the command line's own way in makes one; a token, a job, a guest, a
    /// portal or the machine's background work cannot become this kind. The
    /// chain names it `operator`, so a command is not mistaken for work nobody
    /// asked for.
    pub fn operator() -> Self {
        Self {
            user: "operator".into(),
            email: String::new(),
            role: Role::Owner,
            session: None,
            kind: OPERATOR.into(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: None,
            added: None,
            delegation: None,
            view_only: false,
            script_grants: None,
        }
    }

    /// Refuse what a token can be that is not a session: a ticket for
    /// listening, and a connector's access token, which is for the
    /// connector's own door (spec 036) and no other. Every way in that reads
    /// a bearer token itself, outside the connector's door and the event
    /// stream, asks this, so the rule is said once.
    pub fn refuse_unless_a_session(&self) -> Result<()> {
        if self.kind == "stream" || self.connector.is_some() {
            return Err(crate::error::AppError::forbidden("identity.not_a_session"));
        }
        Ok(())
    }

    /// Whether this person may open a module the workspace has (spec 037):
    /// every one, unless an owner or a manager narrowed them to a list.
    pub fn reaches(&self, module: &str) -> bool {
        self.modules
            .as_ref()
            .is_none_or(|modules| modules.iter().any(|key| key == module))
    }

    /// A check about another account (spec 149): the role, the added list and
    /// the delegation, only while that delegation holds at `now`. Not a
    /// session, so none of a session's marks, and not the read that clears a
    /// due delegation.
    pub fn of_account(user: &User, now: DateTime<Utc>) -> Result<Self> {
        let (added, delegation) = carried(user);
        let delegation = delegation.filter(|held| still_holds(held, now));
        Ok(Self {
            user: user.id.clone(),
            email: user.email.clone(),
            role: user.role.parse()?,
            session: None,
            kind: "person".into(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: user.modules.clone(),
            added,
            delegation,
            view_only: false,
            script_grants: None,
        })
    }

    pub fn is_system(&self) -> bool {
        self.kind == "system"
    }

    /// Whether this is the operator at the server's own command line.
    pub fn is_operator(&self) -> bool {
        self.kind == OPERATOR
    }

    /// Whether this is a person at a keyboard or in their app: the only kind
    /// that can answer an act that asks a person (security review
    /// 2026-11-27, finding 3).
    pub fn is_person(&self) -> bool {
        self.kind == "person"
    }

    /// Whether an agent holds this token: one on this machine with its
    /// person's whole authority (`issue_agent_session`), or one under the
    /// rights a person lent it, through a connector or the assistant. Either
    /// way it runs nothing only a person may run: what moves money, binds in
    /// law, leaves the workspace or asks to be confirmed is kept as a
    /// proposal (spec 211 §3).
    pub fn is_agent(&self) -> bool {
        self.kind == "agent"
    }

    /// Somebody with no session, calling a read a product opens to anybody
    /// (spec 032). Named as a stranger in the log, never as the system: the
    /// system is the machine's own work, and this is nobody's.
    pub fn stranger() -> Self {
        Self {
            user: "public".into(),
            email: String::new(),
            role: Role::Staff,
            session: None,
            kind: "public".into(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: None,
            added: None,
            delegation: None,
            view_only: false,
            script_grants: None,
        }
    }

    pub fn is_stranger(&self) -> bool {
        self.kind == "public"
    }

    /// A person's report sent on a schedule (spec 133): the machine drawing
    /// a screen as that person is now — their role and the modules they are
    /// narrowed to, read at the moment it is drawn — with no session. The
    /// registry lets it read and nothing else, and the chain names the
    /// person, not the machine. Made only from the machine's own context
    /// (`Ctx::as_scheduled_by`), so no session can become one.
    pub(crate) fn scheduled(user: User) -> Result<Self> {
        if user.state()? == UserState::Disabled {
            return Err(AppError::forbidden("identity.disabled"));
        }
        Ok(Self {
            role: user.role.parse()?,
            user: user.id,
            email: user.email,
            session: None,
            kind: SCHEDULED.into(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: user.modules,
            // A scheduled read carries the narrowing and neither of these
            // (spec 149), even when the account holds them.
            added: None,
            delegation: None,
            view_only: false,
            script_grants: None,
        })
    }

    /// The person who wrote an automation rule, as the rule's run (spec 178):
    /// what they may do now, and refused once they may not sign in. Made only
    /// by `Ctx::as_rules_author`, so no session can become one.
    pub(crate) fn rules_author(user: User) -> Result<Self> {
        if !user.state()?.may_sign_in() {
            return Err(AppError::forbidden("identity.disabled"));
        }
        Ok(Self {
            role: user.role.parse()?,
            user: user.id,
            email: user.email,
            session: None,
            kind: "automation".into(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: user.modules,
            added: user.added,
            delegation: user.delegation,
            view_only: false,
            script_grants: None,
        })
    }

    /// Whether this is a person's report drawn on a schedule (spec 133).
    pub fn is_scheduled(&self) -> bool {
        self.kind == SCHEDULED
    }

    /// An outside actor the machine acts for (Yerly, 2026-10-06; spec 036):
    /// Yerly Tech's support console, by one of its accounts, acting through a
    /// product's company door. It holds the machine's authority, as `system`
    /// does, and is named in the chain and keyed by `once::call` by its own
    /// name, `console:<number>`, never as the system, so the chain says which
    /// account of the console did it. Made only from the machine's own
    /// context (`Ctx::acting_for`), so no session can become one.
    pub(crate) fn outside(kind: &str, account: &str) -> Result<Self> {
        if !is_outside_kind(kind) {
            return Err(AppError::new("context.not_an_outside_actor").with("kind", kind));
        }
        let fits = !account.is_empty()
            && account.len() <= 64
            && account
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !fits {
            return Err(AppError::new("context.not_an_outside_actor").with("kind", kind));
        }
        Ok(Self {
            user: format!("{kind}:{account}"),
            email: String::new(),
            role: Role::Owner,
            session: None,
            kind: kind.to_string(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: None,
            added: None,
            delegation: None,
            view_only: false,
            script_grants: None,
        })
    }

    /// A workspace script (spec 135): named `script:<id>` in the chain, holding
    /// exactly the actions granted to the version that is running.
    pub fn script(id: &str, grants: Vec<String>) -> Self {
        Self {
            user: format!("script:{id}"),
            email: String::new(),
            role: Role::Staff,
            session: None,
            kind: "script".into(),
            portal: None,
            guest: None,
            lendings: Vec::new(),
            connector: None,
            modules: None,
            added: None,
            delegation: None,
            view_only: false,
            script_grants: Some(grants),
        }
    }

    pub fn is_script(&self) -> bool {
        self.kind == "script"
    }

    /// A guest holding a pass for one record (spec 032). Named in the chain
    /// and on every row it writes by the pass and the record —
    /// `guest:<pass>@<record>` — never by a name the guest typed, so two
    /// guests at one table are two names and neither is a person's.
    pub fn guest(pass: &str, record: &str) -> Self {
        Self {
            user: format!("guest:{pass}@{record}"),
            email: String::new(),
            role: Role::Staff,
            session: Some(pass.to_string()),
            kind: "guest".into(),
            portal: None,
            guest: Some(record.to_string()),
            lendings: Vec::new(),
            connector: None,
            modules: None,
            added: None,
            delegation: None,
            view_only: false,
            script_grants: None,
        }
    }
}

/// One `identity.delegation_lapsed` entry (spec 149): the subject is the
/// manager's account, before is the delegation and after is none. The address
/// stays empty, as every entry's does.
///
/// A role change is the caller's own act: `acting_for` is read from a
/// delegation that principal carries, and `for_owner` is none. A lapse when
/// the end is reached is the machine's act. The machine carries no delegation,
/// so `for_owner` names the owner the delegation was held for.
pub(crate) async fn note_delegation_lapsed(
    handle: &Handle,
    principal: &Principal,
    tenant: &str,
    manager: &str,
    before: &Delegation,
    for_owner: Option<&str>,
) -> Result<()> {
    let before = serde_json::to_value(before).map_err(|err| {
        tracing::error!(error = %err, "a delegation could not be written into the chain");
        AppError::internal("audit.not_written")
    })?;
    let record = crate::audit::Record {
        tenant,
        action: "identity.delegation_lapsed",
        principal,
        input: None,
        before: Some(before),
        after: None,
        subject: Some(crate::audit::Subject {
            kind: "app_user".into(),
            id: manager.to_string(),
        }),
    };
    match for_owner {
        Some(owner) => crate::audit::write_naming_the_owner(handle, record, owner).await?,
        None => crate::audit::write(handle, record).await?,
    };
    Ok(())
}

/// The first read that builds a principal for a session or an API key, when
/// `until` is due, clears the field and writes the one lapse (spec 149). A
/// later read finds none and writes nothing. Returns the account to copy
/// from, with the delegation gone once it has lapsed.
pub(crate) async fn lapse_if_due(handle: &Handle, user: User) -> Result<User> {
    let Some(held) = user.delegation.clone() else {
        return Ok(user);
    };
    if still_holds(&held, handle.now()) {
        return Ok(user);
    }
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('app_user', $id)
                 SET delegation = NONE, version += 1
             WHERE delegation.until != NONE AND delegation.until <= <datetime>$now
             RETURN BEFORE",
        )
        .bind(("id", user.id.clone()))
        .bind(("now", handle.now()))
        .await
        .map_err(AppError::from)?;
    let before: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let Some(before) = before else {
        return get_by_id(handle, &user.id).await;
    };
    let dropped = before
        .get("delegation")
        .cloned()
        .ok_or_else(|| AppError::internal("identity.not_updated"))?;
    let dropped: Delegation = serde_json::from_value(dropped).map_err(|err| {
        tracing::error!(error = %err, "a due delegation could not be read back");
        AppError::internal("identity.not_updated")
    })?;
    let tenant = handle.tenant_key().to_string();
    let machine = Principal::system();
    note_delegation_lapsed(
        handle,
        &machine,
        &tenant,
        &user.id,
        &dropped,
        Some(dropped.owner.as_str()),
    )
    .await?;
    get_by_id(handle, &user.id).await
}

/// A takeout, when a delegation's end is due, clears it and writes the one
/// lapse (spec 149). The same clear a session and an API key do on their
/// first read. One that is not due is left for the takeout to carry.
pub(crate) async fn lapse_due_delegations(handle: &Handle) -> Result<()> {
    // A takeout of a workspace whose accounts are not there yet has nothing
    // to lapse. Asking the table would fail the takeout.
    let mut response = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?;
    let info: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let accounts = info
        .as_ref()
        .and_then(|info| info.get("tables"))
        .and_then(|tables| tables.get("app_user"))
        .is_some();
    if !accounts {
        return Ok(());
    }
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {USER_FIELDS} FROM app_user
             WHERE delegation.until != NONE AND delegation.until <= <datetime>$now"
        ))
        .bind(("now", handle.now()))
        .await
        .map_err(AppError::from)?;
    let due: Vec<User> = response.take(0).map_err(AppError::from)?;
    for user in due {
        lapse_if_due(handle, user).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ticket for listening and a connector's token are refused as no
    /// session, with the same code the door gives; a person's session, an
    /// agent's own and the machine pass.
    #[test]
    fn a_ticket_and_a_connectors_token_are_no_session() {
        let mut ticket = Principal::system();
        ticket.kind = "stream".into();
        let mut connector = Principal::system();
        connector.kind = "agent".into();
        connector.connector = Some("connector:1".into());
        for refused in [&ticket, &connector] {
            let err = refused.refuse_unless_a_session().expect_err("no session");
            assert_eq!(err.code, "identity.not_a_session");
            assert_eq!(err.status, 403);
        }
        let mut person = Principal::system();
        person.kind = "person".into();
        let mut agent = Principal::system();
        agent.kind = "agent".into();
        for passes in [&person, &agent, &Principal::system()] {
            passes.refuse_unless_a_session().expect("a session");
        }
    }
}
