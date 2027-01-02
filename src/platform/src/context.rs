//! The request context: which tenant, and who.
//!
//! Everything a module does starts from one of these, and one of these cannot
//! be made without both halves. That is the whole point of the type. In the
//! previous system a handler received a database pool and a bag of optional
//! values, so "which organisation is this" was a question every one of 243 call
//! sites answered for itself, and twenty-six of them answered it wrongly.
//!
//! Here the tenant is decided once, at the door, and it decides which database
//! the handle points at. A handler cannot reach another tenant because it has
//! no way to name one.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use crate::db::{Db, Handle, TenantId};
use crate::entitlement;
use crate::error::{AppError, Result};
use crate::files::Store;
use crate::identity::{self, Principal, Role};
use crate::tenant;

/// What a refusal names where no action was running: a public page, a
/// provider's notice.
const OUTSIDE_A_CALL: &str = "door";

/// The approval requests one call waits for, shared by every copy of its
/// context.
#[derive(Clone, Default)]
pub(crate) struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    /// `requests` is one id, or several with a space between them.
    pub(crate) fn add(&self, requests: &str) {
        let Ok(mut asked) = self.0.lock() else {
            tracing::error!("the approval slot is poisoned; the write will read as made");
            return;
        };
        for request in requests.split_whitespace() {
            if !asked.iter().any(|known| known == request) {
                asked.push(request.to_string());
            }
        }
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().map(|asked| asked.clone()).unwrap_or_default()
    }
}

/// One request, or one job, with everything it is allowed to touch.
#[derive(Clone)]
pub struct Ctx {
    tenant: TenantId,
    handle: Handle,
    /// The database that holds what belongs to no tenant. Kept so that a
    /// handler can read the workspace it is working in without being handed a
    /// second connection factory it could use to reach another.
    db: Db,
    /// Where this tenant's files are. A handler may touch what its context
    /// gives it and nothing else, and files are part of what it may touch.
    files: Store,
    principal: Principal,
    /// Which modules this tenant may use, read once at the door. A request that
    /// took a second opinion halfway through would be a request that behaves
    /// differently depending on when a grant was edited.
    entitled: Arc<BTreeSet<String>>,
    /// Live modules a write must not touch, read once at the door with the
    /// grants (spec 145). A trial that ended leaves every app but the one it
    /// keeps in this set for ninety days.
    read_only: Arc<BTreeSet<String>>,
    /// The workspace's own modules, before the person was narrowed to some of
    /// them (spec 037): what tells "this workspace does not have it" from "this
    /// person may not open it" when an action is refused.
    workspace: Arc<BTreeSet<String>>,
    /// One schema lookup per absent grant per call, shared by all its lines.
    kept: Arc<tokio::sync::Mutex<BTreeMap<String, bool>>>,
    /// What the thing being changed looked like before. A handler that reads a
    /// record on its way to changing it leaves it here, and the audit entry
    /// picks it up. Nothing generic can fetch this: only the handler knows
    /// what it is about to touch.
    before: Arc<Mutex<Option<serde_json::Value>>>,
    /// Fields of this one call that are somebody's personal data beyond those
    /// its action declares: a field of the workspace's own marked personal
    /// (spec 134) is known only once the call has read its definition, and
    /// the chain hides it as it hides a declared one.
    personal: Arc<Mutex<Vec<String>>>,
    /// The approval requests this one call waits for: the one it left instead
    /// of its write (`approval::waiting_answer`), and those the calls it made
    /// left (`Registry::call`). The dispatch reads them here, so a call waits
    /// for a decision because it or a call of its own asked for one, never
    /// because of anything its answer says.
    approval: Asked,
    /// Everybody who had a hand in asking for the work this context does, the
    /// first to ask first (`asked_by`). Read from the core's own rows by the
    /// registry and the import and carried by every copy; nothing a caller
    /// sends reaches it.
    askers: Arc<Vec<String>>,
    /// Server sample from the request whose approval is executing.
    pub(crate) requested_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The current principal supplies the delivery authority only.
    delivering: bool,
    /// The step read before this decision's guards and audit opening.
    pub(crate) decision: Option<Arc<crate::approval::Waiting>>,
    /// The workspace's timezone, read once at the door with the rest of the
    /// tenant record, so that "today" is the workspace's day (contract rule 15).
    timezone: String,
    /// The language the reader asked for, as the door read it (`tr`, `en`,
    /// `de`). Text a module writes on a screen says its words in this one.
    language: String,
}

impl Ctx {
    /// The door: a tenant that is open, and a token that is still good.
    ///
    /// Both halves are checked here and nowhere else. A suspended tenant is
    /// refused before the token is even looked at, so a valid session cannot
    /// keep a closed workspace working.
    pub async fn open(db: &Db, files: &Store, tenant_key: &str, token: &str) -> Result<Self> {
        Self::open_from(db, files, tenant_key, token, None).await
    }

    /// `open`, from a device the door named in this product's words (spec
    /// 037): written on the session the first time it is used.
    pub async fn open_from(
        db: &Db,
        files: &Store,
        tenant_key: &str,
        token: &str,
        device: Option<&str>,
    ) -> Result<Self> {
        let (tenant, handle, timezone) = open_tenant(db, tenant_key).await?;
        handle.note_request();
        let principal = identity::authenticate_from(&handle, token, device).await?;
        remember_companies(&handle, &principal).await?;
        let workspace = entitlement::live(db, tenant.as_str()).await?;
        let entitled = reachable(&workspace, &principal);
        let handle = approval_reader(handle, &principal, &entitled);
        let read_only = entitlement::read_only(db, tenant.as_str()).await?;
        Ok(Self {
            tenant,
            handle: handle
                .closed_to(OUTSIDE_A_CALL, read_only.clone())
                .with_trigger(principal.trigger())
                .with_origin(principal.account().into_iter().map(str::to_owned).collect()),
            db: db.clone(),
            files: files.clone(),
            principal,
            entitled: Arc::new(entitled),
            read_only: Arc::new(read_only),
            workspace: Arc::new(workspace),
            kept: Default::default(),
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            askers: Default::default(),
            requested_at: None,
            delivering: false,
            decision: None,
            timezone,
            language: "en".into(),
        })
    }

    /// The door for an event stream: a ticket, spent on the way in.
    ///
    /// A browser's event stream cannot carry a header, so what it presents
    /// travels in an address and can end up in a log. A ticket that works once
    /// and for a minute is worth nothing by the time anybody reads that log.
    pub async fn open_with_ticket(
        db: &Db,
        files: &Store,
        tenant_key: &str,
        ticket: &str,
    ) -> Result<Self> {
        let (tenant, handle, timezone) = open_tenant(db, tenant_key).await?;
        handle.note_request();
        let principal = identity::spend_ticket(&handle, ticket).await?;
        remember_companies(&handle, &principal).await?;
        let workspace = entitlement::live(db, tenant.as_str()).await?;
        let entitled = reachable(&workspace, &principal);
        let handle = approval_reader(handle, &principal, &entitled);
        let read_only = entitlement::read_only(db, tenant.as_str()).await?;
        Ok(Self {
            tenant,
            handle: handle
                .closed_to(OUTSIDE_A_CALL, read_only.clone())
                .with_trigger(principal.trigger())
                .with_origin(principal.account().into_iter().map(str::to_owned).collect()),
            db: db.clone(),
            files: files.clone(),
            principal,
            entitled: Arc::new(entitled),
            read_only: Arc::new(read_only),
            workspace: Arc::new(workspace),
            kept: Default::default(),
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            askers: Default::default(),
            requested_at: None,
            delivering: false,
            decision: None,
            timezone,
            language: "en".into(),
        })
    }

    /// The machine acting for itself: migrations, scheduled work, sign-up.
    /// Still a principal, so the audit trail can say so plainly.
    ///
    /// Server and door only, checked by `module_boundary`: it opens any
    /// workspace by its key, so module code never calls it (ADR 0010, amended
    /// 2026-12-09). A handler reaches another workspace only through
    /// `in_a_member`.
    pub async fn system(db: &Db, files: &Store, tenant_key: &str) -> Result<Self> {
        let (tenant, handle, timezone) = open_tenant(db, tenant_key).await?;
        let entitled = entitlement::live(db, tenant.as_str()).await?;
        let read_only = entitlement::read_only(db, tenant.as_str()).await?;
        Ok(Self {
            tenant,
            handle: handle.closed_to(OUTSIDE_A_CALL, read_only.clone()),
            db: db.clone(),
            files: files.clone(),
            principal: Principal::system(),
            workspace: Arc::new(entitled.clone()),
            entitled: Arc::new(entitled),
            read_only: Arc::new(read_only),
            kept: Default::default(),
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            askers: Default::default(),
            requested_at: None,
            delivering: false,
            decision: None,
            timezone,
            language: "en".into(),
        })
    }

    /// The operator at the server's own command line: the person who typed an
    /// admin command, with the machine's authority and no session. Only the
    /// command line's own way in makes one, so no token, job, guest or portal
    /// can become this kind; the chain names it `operator`.
    pub async fn operator(db: &Db, files: &Store, tenant_key: &str) -> Result<Self> {
        let (tenant, handle, timezone) = open_tenant(db, tenant_key).await?;
        let entitled = entitlement::live(db, tenant.as_str()).await?;
        let read_only = entitlement::read_only(db, tenant.as_str()).await?;
        Ok(Self {
            tenant,
            handle: handle.closed_to(OUTSIDE_A_CALL, read_only.clone()),
            db: db.clone(),
            files: files.clone(),
            principal: Principal::operator(),
            workspace: Arc::new(entitled.clone()),
            entitled: Arc::new(entitled),
            read_only: Arc::new(read_only),
            kept: Default::default(),
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            askers: Default::default(),
            requested_at: None,
            delivering: false,
            decision: None,
            timezone,
            language: "en".into(),
        })
    }

    /// Somebody with no session, for a read a product opens to anybody (spec
    /// 032). The registry lets this context call `<module>.public` and
    /// nothing else.
    pub async fn stranger(db: &Db, files: &Store, tenant_key: &str) -> Result<Self> {
        let (tenant, handle, timezone) = open_tenant(db, tenant_key).await?;
        handle.note_request();
        let entitled = entitlement::live(db, tenant.as_str()).await?;
        let read_only = entitlement::read_only(db, tenant.as_str()).await?;
        Ok(Self {
            tenant,
            handle: handle
                .with_trigger(Principal::stranger().trigger())
                .for_approvals(BTreeSet::new())
                .closed_to(OUTSIDE_A_CALL, read_only.clone()),
            db: db.clone(),
            files: files.clone(),
            principal: Principal::stranger(),
            workspace: Arc::new(entitled.clone()),
            entitled: Arc::new(entitled),
            read_only: Arc::new(read_only),
            kept: Default::default(),
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            askers: Default::default(),
            requested_at: None,
            delivering: false,
            decision: None,
            timezone,
            language: "en".into(),
        })
    }

    /// The machine acting for an outside actor (Yerly, 2026-10-06; spec 036):
    /// Yerly Tech's support console as `acting_for("console", "<number>")`, through a
    /// product's company door. Every call goes through the registry with the
    /// machine's authority, and the chain and `once::call` name the actor,
    /// `console:<number>`, never `system`. Refused on any context but the
    /// machine's own, so a session can never become one, and for a kind the
    /// platform uses itself or an account that is not a plain word.
    pub fn acting_for(&self, kind: &str, account: &str) -> Result<Self> {
        if !self.principal.is_system() {
            return Err(AppError::forbidden("context.not_the_machine"));
        }
        Ok(Self {
            principal: Principal::outside(kind, account)?,
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            ..self.clone()
        })
    }

    /// The machine drawing a person's scheduled report as that person is now
    /// (spec 133): their role and narrowing read from their row, refused
    /// when they are disabled or gone. Refused on any context but the
    /// machine's own; the registry lets it read and nothing else.
    pub async fn as_scheduled_by(&self, user: &str) -> Result<Self> {
        if !self.principal.is_system() {
            return Err(AppError::forbidden("context.not_the_machine"));
        }
        let person = crate::identity::get_by_id(&self.handle, user).await?;
        let principal = Principal::scheduled(person)?;
        // A scope of its own. The machine's handle stays open while this
        // draw is narrowed to the person it is drawn for.
        let handle = self.handle.with_its_own_companies();
        remember_companies(&handle, &principal).await?;
        let handle = approval_reader(handle, &principal, &self.workspace);
        Ok(Self {
            principal,
            handle,
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            ..self.clone()
        })
    }

    /// An automation rule acting as the person who wrote it, as they are now
    /// (spec 178): their role, the modules they reach and their companies,
    /// whoever's write or whichever pass set it off. Only the rules engine
    /// makes one. It is never a person at a keyboard, so it is refused what
    /// asks for one, and an approval the owner put on an action holds for it.
    pub(crate) async fn as_rules_author(&self, user: &str) -> Result<Self> {
        let person = crate::identity::get_by_id(&self.handle, user).await?;
        let principal = Principal::rules_author(person)?;
        let handle = self.handle.with_its_own_companies();
        remember_companies(&handle, &principal).await?;
        let handle = approval_reader(handle, &principal, &self.workspace);
        Ok(Self {
            entitled: Arc::new(reachable(&self.workspace, &principal)),
            principal,
            handle: handle.with_trigger(
                self.handle
                    .conn()
                    .triggered_by
                    .clone()
                    .or_else(|| Some(user.to_owned())),
            ),
            askers: Arc::new(self.set_going_by()),
            requested_at: None,
            delivering: false,
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            ..self.clone()
        })
    }

    /// This instant, by the clock the database was given.
    pub fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.db.clock().now()
    }

    /// When the input reached the server, before any wait for approval.
    pub fn received_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.requested_at.unwrap_or_else(|| self.now())
    }

    /// Today, where the workspace is (contract rule 15). The one door to a day:
    /// a rule about "today" compares with a day an action wrote on the row from
    /// here, never with the database's `time::now()`, which knows neither the
    /// workspace's timezone nor a test's clock (ADR 0014, idiom 19).
    pub fn today(&self) -> crate::clock::LocalDay {
        self.db.clock().today(&self.timezone)
    }

    /// The workspace's timezone, as its record holds it.
    pub fn timezone(&self) -> &str {
        &self.timezone
    }

    /// The language the reader asked for, as a dictionary code (`tr`, `en`,
    /// `de`). A module that writes text on a screen says it in these words.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// The same context, saying which language the reader asked for.
    pub fn with_language(mut self, language: &str) -> Self {
        self.language = language.to_string();
        self
    }

    /// The tenant's database, already pointed at the right one.
    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    /// The companies this request belongs to (spec 189), in the order the
    /// membership is stored. Empty when the request sees every company, and
    /// empty when a person belongs to none of several.
    pub fn companies(&self) -> Vec<String> {
        self.handle.company_scope().companies
    }

    /// The company this request is working in. None when it has not got one.
    pub fn current_company(&self) -> Option<String> {
        self.handle.company_scope().current
    }

    /// Whether a company-tagged read is left unfiltered. The machine, a
    /// stranger, a guest and a portal are. A person is not.
    pub fn sees_every_company(&self) -> bool {
        !self.handle.company_scope().restricted
    }

    pub fn tenant(&self) -> &TenantId {
        &self.tenant
    }

    /// This tenant's files.
    pub fn files(&self) -> &Store {
        &self.files
    }

    /// The platform's own database, for the few reads that are about the
    /// workspace rather than inside it: what it is called, where it lives, what
    /// it may use.
    pub async fn platform(&self) -> Result<Handle> {
        self.db.platform().await
    }

    /// The database this context was opened on, clock included.
    ///
    /// Server and door only, checked by `module_boundary`: every workspace
    /// opens from it, so module code never calls it (ADR 0010, amended
    /// 2026-12-09). A module reads the platform through what takes the
    /// context, as `site_host::Hosts::of` does.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// Another workspace of this one's group, to read its figures (spec 083):
    /// the one way a handler reaches a workspace other than its own. Opened
    /// only when both are members of one group and the person asking is an
    /// active owner of the other one too, by the same address; as the
    /// machine, so what it reads is what that workspace's owner would. Anything
    /// else is the same refusal, so a stranger learns nothing of the group.
    pub async fn in_a_member(&self, tenant: &str) -> Result<Self> {
        let refused = || AppError::forbidden("group.not_yours");
        if !crate::group::together(&self.platform().await?, self.tenant.as_str(), tenant).await? {
            return Err(refused());
        }
        let other = Self::system(&self.db, &self.files, tenant).await?;
        let owner = crate::identity::get_user(other.handle(), &self.principal.email)
            .await
            .map_err(|_| refused())?;
        if owner.role != "owner" || owner.state != "active" {
            return Err(refused());
        }
        Ok(other)
    }

    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    pub fn role(&self) -> Role {
        self.principal.role
    }

    /// Settings reserved to the workspace owner do not travel with a
    /// delegation or an extra grant. Check the person's own authority.
    pub fn administers_workspace(&self) -> bool {
        crate::permission::allows(self.role(), "tenant.admin")
    }

    /// Whether this tenant may use the module an action belongs to. The
    /// platform's own actions are not modules and are always available: without
    /// that, a tenant with no grants could not sign in to be told so.
    pub fn may_use(&self, action: &str) -> bool {
        let module = entitlement::module_of(action);
        entitlement::is_platform(module) || self.entitled.contains(module)
    }

    /// Whether a write in this module is refused. The module stays open to
    /// read. The platform's own modules are never in the set.
    pub fn is_read_only(&self, module: &str) -> bool {
        self.read_only.contains(module)
    }

    /// Refuse a write in a module the trial left read-only. The registry asks
    /// this before every write action; a door that writes around the registry
    /// asks it here itself, so every way in says the same refusal.
    pub fn refuse_read_only(&self, module: &str, action: &str) -> Result<()> {
        if self.is_read_only(module) {
            return Err(AppError::forbidden(crate::error::READ_ONLY)
                .with("action", action)
                .with("module", module)
                .with("app", format!("{module}.module_name")));
        }
        Ok(())
    }

    /// Asked before money is: every module that has to write to finish what is
    /// paid for is open, or the refusal names the one that is not, before a
    /// payment, a pay link or a pending transaction exists. Whoever starts
    /// something that ends in a payment asks it. Money that has already arrived
    /// is not asked: it is kept, and what it paid for is finished
    /// (`docs/module-contract.md`).
    pub fn ask_before_the_money(&self, action: &str, modules: &[&str]) -> Result<()> {
        modules
            .iter()
            .try_for_each(|module| self.refuse_read_only(module, action))
    }

    /// Whether the workspace has a module at all, whether or not this person
    /// may open it (spec 037).
    pub fn workspace_has(&self, module: &str) -> bool {
        self.workspace.contains(module)
    }

    /// Whether this workspace keeps a module's records, including after it
    /// was switched off. This answers questions about existing records only.
    pub async fn workspace_keeps_records(&self, module: &str) -> Result<bool> {
        if self.workspace_has(module) {
            return Ok(true);
        }
        let mut kept = self.kept.lock().await;
        if let Some(answer) = kept.get(module) {
            return Ok(*answer);
        }
        let defined = crate::schema::definitions_version(self.handle(), module)
            .await?
            .is_some();
        kept.insert(module.to_owned(), defined);
        Ok(defined)
    }

    /// The workspace's own modules, sorted (spec 037).
    pub fn workspace_modules(&self) -> Vec<String> {
        self.workspace.iter().cloned().collect()
    }

    /// Which modules this tenant may use, for a navigation menu to read.
    pub fn entitled(&self) -> &BTreeSet<String> {
        &self.entitled
    }

    /// Who to name in an audit entry: the person, even when an agent is holding
    /// the token. An agent is never an actor of its own.
    pub fn actor(&self) -> &str {
        &self.principal.user
    }

    /// Who asked for the write being carried out: every account that had a
    /// hand in asking for it, the first to ask first, without the one it runs
    /// as. Delivery keeps every origin account even if one also drained the queue.
    ///
    /// A write that waited for a second person's yes runs as whoever said it,
    /// so `principal` names the approver. This names the people before them,
    /// as many questions deep as it went, and is the same in the handler, its
    /// guards and hooks, and every call made with this context. An import, a
    /// script and an automation rule name whoever started them, whether or not
    /// anybody was asked. It is read from the core's own records: nothing in
    /// an input can change it.
    pub fn asked_by(&self) -> Vec<String> {
        self.askers
            .iter()
            .filter(|asker| self.delivering || **asker != self.principal.user)
            .cloned()
            .collect()
    }

    /// The pass keeps the execution principal for permission checks.
    /// A later approval or load must not append it to the saved origin.
    pub(crate) fn on_delivery(&self) -> bool {
        self.delivering
    }

    /// Everybody who asked, whoever this runs as: what a request, a proposal
    /// or an import made from here keeps. One made by the only person who
    /// asked names them already.
    pub(crate) fn askers(&self) -> &[String] {
        match self.askers.as_slice() {
            [only] if !self.delivering && *only == self.principal.user => &[],
            askers => askers,
        }
    }

    /// Keep accounts in order of first appearance when combining stored
    /// origins with the accounts behind a later write.
    pub fn asking_accounts(people: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut askers: Vec<String> = Vec::new();
        for asker in people {
            // Legacy requested_by is a record link even for a synthetic
            // principal. Accounts have bare ids, including after deletion.
            if !asker.contains(':')
                && !matches!(asker.as_str(), "" | "public" | "system" | "operator")
                && !askers.contains(&asker)
            {
                askers.push(asker);
            }
        }
        askers
    }

    /// Reuse only the approval participants for separation of duties.
    /// The audit list also includes people who configured the work.
    pub(crate) fn with_approval_chain(mut self, people: Vec<String>) -> Self {
        self.handle = self
            .handle
            .with_approval_chain(Self::asking_accounts(people));
        self
    }

    /// A proposal, an import job and an approved write all resume earlier
    /// work. Keep setup credits separate from the people who must stand aside.
    pub(crate) fn continuing(&self, askers: Vec<String>, mut participants: Vec<String>) -> Self {
        participants.extend(self.handle.conn().approval_chain.iter().cloned());
        self.also_asked_by(askers).with_approval_chain(participants)
    }

    /// Preserve known accounts even when an older setup has no requester list.
    pub fn with_missing_history(mut self, missing: bool) -> Self {
        if missing {
            self.handle = self.handle.with_unknown_origin(true);
        }
        self
    }

    /// The same context for work these people asked for, before whoever had a
    /// hand in it already.
    pub(crate) fn also_asked_by(&self, first: impl IntoIterator<Item = String>) -> Self {
        let askers = Self::asking_accounts(first.into_iter().chain(self.askers.iter().cloned()));
        let mut ctx = Self {
            askers: Arc::new(askers),
            ..self.clone()
        };
        let origin = ctx.set_going_by();
        ctx.handle = ctx.handle.with_origin(origin);
        ctx
    }

    /// Who had a hand in what this context sets going under another name: a
    /// script's work or a rule's was asked for by whoever's call it runs in.
    /// The machine, a guest and another script are no account.
    pub fn set_going_by(&self) -> Vec<String> {
        let mut askers = self.askers.to_vec();
        let me = &self.principal;
        if !self.delivering
            && let Some(account) = me.account()
            && !askers.contains(&me.user)
        {
            askers.push(account.to_owned());
        }
        askers
    }

    /// Keep the authority and company scope of the pass. Its caller and
    /// anyone who requested the pass are unrelated to the queued write.
    pub(crate) fn for_delivery(&self, origin: Vec<String>, trigger: Option<String>) -> Self {
        Self {
            askers: Default::default(),
            requested_at: None,
            delivering: true,
            handle: self
                .handle
                .clone()
                .with_approval_chain(Vec::new())
                .with_unknown_origin(false)
                .with_trigger(trigger.or_else(|| origin.last().cloned())),
            ..self.clone()
        }
        .also_asked_by(origin)
    }

    /// The same context with an empty before-image and no approval asked, for
    /// one call.
    ///
    /// The slot is filled once and never cleared, so a context that runs two
    /// calls, as a pass of scheduled jobs does, would hand the first call's
    /// before-image to the second, and the chain would certify it forever.
    pub(crate) fn for_one_call(&self) -> Self {
        Self {
            kept: Default::default(),
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            approval: Asked::default(),
            decision: None,
            ..self.clone()
        }
    }

    /// `for_one_call`, for the action, the hook or the subscriber named: its
    /// handle writes in no read-only module but its own. Its own is the
    /// registry's to refuse, which knows a write from a read; another one's is
    /// reached through what modules offer each other, where nobody asks whose
    /// table it is. The platform's own actions stay open: a person's erasure
    /// and a takeout reach every module. Of the requests that wait for a yes it
    /// reads its own module's alone.
    ///
    /// Outside a call every read-only module is closed: each way of making a
    /// context says so (`OUTSIDE_A_CALL`), so a door that writes without the
    /// registry is refused without having to ask.
    pub(crate) fn for_action(&self, name: &str) -> Self {
        let own = entitlement::module_of(name);
        let closed = if entitlement::is_platform(own) {
            BTreeSet::new()
        } else {
            self.read_only_but(own)
        };
        // What it reads of the requests waiting for a yes is its own module's.
        let allowed = self.may_use(name)
            && self.principal.reaches(own)
            && crate::permission::allows_for(&self.principal, "approvals.read");
        let asked = allowed.then(|| own.to_owned()).into_iter().collect();
        Self {
            handle: self
                .handle
                .closed_to(name, closed)
                .for_approvals(asked)
                .with_origin(self.set_going_by()),
            ..self.for_one_call()
        }
    }

    /// The same context, for a door that has to write in this one module
    /// whether or not it is read-only: what happened outside has happened, and
    /// refusing to hear of it does not undo it. Every other read-only module
    /// stays closed. `tests/source.rs` holds the doors that may, each with why.
    pub fn still_writing_in(&self, module: &str) -> Self {
        Self {
            handle: self
                .handle
                .closed_to(OUTSIDE_A_CALL, self.read_only_but(module)),
            ..self.clone()
        }
    }

    /// The handle an approved request's work runs on. The door it comes through
    /// is the platform's, which writes everywhere; the work is `action`'s, so it
    /// is refused where that action would be: while its own module is read-only,
    /// and in the tables of any other that is. A role or an account is the
    /// platform's own record and closed by no module. An erasure reaches every
    /// module, as it does without a request.
    pub(crate) fn for_approved_work(&self, action: &str) -> Result<Handle> {
        if action == crate::erasure::RUN {
            return Ok(self.handle.clone());
        }
        self.refuse_read_only(entitlement::module_of(action), action)?;
        Ok(self
            .handle
            .closed_to(action, BTreeSet::clone(&self.read_only)))
    }

    fn read_only_but(&self, own: &str) -> BTreeSet<String> {
        self.read_only
            .iter()
            .filter(|module| module.as_str() != own)
            .cloned()
            .collect()
    }

    /// This run of a workspace script (spec 135): named `script:<id>` in the
    /// chain, holding exactly `grants`. The nested `call`s go through the
    /// registry as this principal. What they ask an approval for, the call this
    /// context came from waits for too.
    pub fn as_script(&self, id: &str, grants: Vec<String>) -> Self {
        Self {
            principal: identity::Principal::script(id, grants),
            askers: Arc::new(self.set_going_by()),
            requested_at: None,
            delivering: false,
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            ..self.clone()
        }
    }

    /// Workspace scripts carry the setup of their approved version as
    /// well as the run or event that triggered it.
    pub fn as_configured_script(&self, id: &str, grants: Vec<String>, setup: Vec<String>) -> Self {
        let trigger = self
            .handle
            .conn()
            .triggered_by
            .clone()
            .or_else(|| setup.last().cloned());
        let mut ctx = self.as_script(id, grants).also_asked_by(setup);
        ctx.handle = ctx.handle.with_trigger(trigger);
        ctx
    }

    /// The same person, with an agent holding the authority (spec 033).
    /// The chain names the person and records the agent's kind.
    pub fn as_an_agent(&self) -> Self {
        let mut principal = self.principal.clone();
        principal.kind = "agent".into();
        Self {
            principal,
            before: Arc::new(Mutex::new(None)),
            personal: Arc::new(Mutex::new(Vec::new())),
            ..self.clone()
        }
    }

    /// The same person, with an agent holding the rights they lent (spec 033,
    /// ADR 0013): the registry lets it call what the lending's set names and
    /// nothing else, spends one of the lending's calls on each, and the chain
    /// names the lending.
    pub fn lent_to_an_agent(&self, lent: crate::lending::Lent) -> Self {
        let mut agent = self.as_an_agent();
        agent.principal.lendings = vec![lent];
        agent
    }

    /// This call, under the one lending that let it through (spec 211): what
    /// it spends and what the chain names, whatever else the agent holds.
    pub(crate) fn under_lending(&self, lent: crate::lending::Lent) -> Self {
        let mut narrowed = self.clone();
        narrowed.principal.lendings = vec![lent];
        narrowed
    }

    /// Say what a record looked like before this call changed it. The audit
    /// entry uses it; calling this twice keeps the first, because the first is
    /// the state the caller actually found.
    pub fn remember<T: serde::Serialize>(&self, before: &T) {
        let Ok(mut slot) = self.before.lock() else {
            tracing::error!("the audit slot is poisoned; the entry will have no before");
            return;
        };
        if slot.is_some() {
            return;
        }
        match serde_json::to_value(before) {
            Ok(value) => *slot = Some(value),
            Err(err) => tracing::error!(error = %err, "a before-image could not be recorded"),
        }
    }

    /// What the handler remembered, if anything.
    pub fn remembered(&self) -> Option<serde_json::Value> {
        self.before.lock().ok().and_then(|slot| slot.clone())
    }

    /// Say that this call waits for a request: one it left instead of its
    /// write, or one a call of its own left.
    pub(crate) fn waits_for(&self, request: &str) {
        self.approval.add(request);
    }

    /// The requests this call waits for, as `Dispatched::approval` says them.
    pub(crate) fn waiting_for(&self) -> Option<String> {
        let asked = self.asked();
        (!asked.is_empty()).then(|| asked.join(" "))
    }

    /// The approval requests this call and the calls it made have left so far,
    /// in the order they were asked. A runner reads it to say what waits.
    pub fn asked(&self) -> Vec<String> {
        self.approval.all()
    }

    /// Where the calls of this call's handler say what they asked for.
    pub(crate) fn asking(&self) -> Asked {
        self.approval.clone()
    }

    /// Say that a field of this call is somebody's personal data, beyond
    /// those its action declares (spec 134): the chain hides it as it hides a
    /// declared one.
    pub fn personal_too(&self, field: &str) {
        if let Ok(mut fields) = self.personal.lock()
            && !fields.iter().any(|known| known == field)
        {
            fields.push(field.to_string());
        }
    }

    /// The fields a handler said are personal (`personal_too`).
    pub fn personal_fields(&self) -> Vec<String> {
        self.personal
            .lock()
            .map(|fields| fields.clone())
            .unwrap_or_default()
    }
}

impl std::fmt::Debug for Ctx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("tenant", &self.tenant.as_str())
            .field("principal", &self.principal.user)
            .field("role", &self.principal.role.as_str())
            .finish()
    }
}

/// The database of a tenant that is open for business, for the one path that
/// runs before anyone is signed in: the sign-in itself.
///
/// It gives out a handle and never a context, so nothing downstream can mistake
/// it for an authenticated request.
pub async fn door(db: &Db, tenant_key: &str) -> Result<Handle> {
    let (_, handle, _) = open_tenant(db, tenant_key).await?;
    // Signing in is a request. The machine's own `Ctx::system` is not, so a
    // job that runs every few seconds does not keep a workspace from going
    // idle (spec 154).
    handle.note_request();
    Ok(handle.for_approvals(BTreeSet::new()))
}

/// A workspace's database for a public page that opens no context: a visitor
/// reads all of it but the requests that wait for a yes and what became of
/// them, and writes in no read-only module. A page that took `Db::tenant`
/// instead would write in every one, so `tests/source.rs` lets a public page
/// have this one alone.
pub async fn for_a_visitor(db: &Db, tenant: &TenantId) -> Result<Handle> {
    let read_only = entitlement::read_only(db, tenant.as_str()).await?;
    Ok(db
        .tenant(tenant)
        .await?
        .closed_to(OUTSIDE_A_CALL, read_only)
        .with_trigger(Principal::stranger().trigger())
        .for_approvals(BTreeSet::new()))
}

/// A tenant that exists, is open for business, and has a database to work in.
async fn open_tenant(db: &Db, tenant_key: &str) -> Result<(TenantId, Handle, String)> {
    let id = TenantId::parse(tenant_key)?;
    let record = tenant::get(db, id.as_str()).await?;
    if !record.state()?.serves_requests() {
        return Err(AppError::forbidden("tenant.not_served")
            .with("tenant", &record.key)
            .with("state", &record.state));
    }
    let handle = db.tenant(&id).await?;
    // The default company's name is the workspace's, once identity keeps
    // companies. A database that does not yet is left alone.
    crate::company_partner::use_workspace_name(&handle, &record.name).await?;
    Ok((id, handle, record.timezone.clone()))
}

/// A direct read outside a handler still has the person's module limits.
/// Guest and public handles have no membership, even when company scope is open.
fn approval_reader(handle: Handle, principal: &Principal, workspace: &BTreeSet<String>) -> Handle {
    let modules = if crate::permission::allows_for(principal, "approvals.read") {
        reachable(workspace, principal)
    } else {
        BTreeSet::new()
    };
    handle.for_approvals(modules)
}

/// Put this principal's companies on the handle (spec 189).
///
/// A person, an agent, a stream, a scheduled draw and an API key are
/// narrowed to `companies_of`. The current company is the session's, when
/// they still belong to it, otherwise the first of those. A portal session is
/// narrowed to the one company its link was issued in, which the session
/// names. The machine, a stranger, a guest and a script are not narrowed
/// here: a script keeps the person's handle, and the others have no
/// membership to read.
async fn remember_companies(handle: &Handle, principal: &Principal) -> Result<()> {
    if principal.kind == "portal" {
        let current = match principal.session.as_deref() {
            Some(session) if !session.is_empty() => {
                identity::current_company_of(handle, session, &principal.user).await?
            }
            _ => None,
        };
        let company = current.unwrap_or_else(|| identity::DEFAULT_COMPANY.to_string());
        handle.restrict_companies(vec![company.clone()], Some(company));
        return Ok(());
    }
    if !member_of_companies(principal) {
        return Ok(());
    }
    let companies = identity::companies_of(handle, &principal.user).await?;
    let current = match principal.session.as_deref() {
        Some(session) if !session.is_empty() => {
            identity::current_company_of(handle, session, &principal.user).await?
        }
        _ => companies.first().cloned(),
    };
    let current = current
        .filter(|company| companies.contains(company))
        .or_else(|| companies.first().cloned());
    handle.restrict_companies(companies.clone(), current);
    // The database rule reads `$auth.companies` from this row, then the
    // reads of this request run on the session it signs (spec 189). A
    // sign-in that fails is this request failing: falling back to the editor
    // connection would skip the rule.
    identity::sync_company_actor(handle, &principal.user, &companies).await?;
    handle.attach_company_session(&principal.user).await?;
    Ok(())
}

/// Whether this principal is narrowed to the companies they belong to.
fn member_of_companies(principal: &Principal) -> bool {
    matches!(
        principal.kind.as_str(),
        "person" | "agent" | "stream" | "scheduled" | "automation" | "portal"
    ) || principal.kind.starts_with("key:")
}

/// What a request may use: the workspace's modules, and of them only those the
/// person reaches when an owner or a manager narrowed them (spec 037). Worked
/// out once at the door, so every menu, screen, stream and agent of the request
/// reads the same set; the person's list is read with their role at every
/// request, so a narrowing holds from the next call of a session already open.
fn reachable(workspace: &BTreeSet<String>, principal: &Principal) -> BTreeSet<String> {
    workspace
        .iter()
        .filter(|module| principal.reaches(module))
        .cloned()
        .collect()
}
