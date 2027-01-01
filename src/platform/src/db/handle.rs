use super::*;

impl Handle {
    pub(crate) fn with_approval_chain(mut self, accounts: Vec<String>) -> Self {
        self.conn.approval_chain = Arc::new(accounts);
        self
    }

    pub(crate) fn with_trigger(mut self, person: Option<String>) -> Self {
        self.conn.triggered_by = person;
        self
    }

    pub(crate) fn with_origin(mut self, accounts: Vec<String>) -> Self {
        self.conn.event_origin = Arc::new(accounts);
        self
    }

    pub(crate) fn with_unknown_origin(mut self, unknown: bool) -> Self {
        self.conn.unknown_origin = unknown;
        self
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    /// This instant, by the clock the database was given (spec 149). A
    /// delegation's end is read against this, never against `time::now()`.
    pub fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .now()
    }

    /// The workspace this handle was opened for. A tenant database is named
    /// `t_` plus that key (`TenantId::database`); the chain names the key.
    pub fn tenant_key(&self) -> &str {
        self.database
            .strip_prefix("t_")
            .unwrap_or(self.database.as_str())
    }

    /// The companies this request may see. A handle the door has not narrowed
    /// is open.
    pub fn company_scope(&self) -> CompanyScope {
        self.companies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Give the call its own scope. A nested call may belong to a different
    /// module and must leave its caller's handle alone.
    pub(crate) fn for_approvals(mut self, modules: std::collections::BTreeSet<String>) -> Self {
        let mut scope = self.company_scope();
        scope.approval_modules = Some(Arc::new(modules));
        self.companies = Arc::new(std::sync::Mutex::new(scope));
        self
    }

    /// Narrow this request to `companies`, working in `current` when that is
    /// one of them. The connection is untouched, so the next request on it
    /// starts open again.
    pub(crate) fn restrict_companies(&self, companies: Vec<String>, current: Option<String>) {
        let mut slot = self
            .companies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = CompanyScope {
            restricted: true,
            companies,
            current,
            approval_modules: slot.approval_modules.clone(),
        };
    }

    /// This request, working in `company`: for a step on a record that keeps
    /// its own company, whichever of theirs the person has open. One they are
    /// not in is refused, and what they may see stays as it was.
    pub fn working_in(&self, company: &str) -> Result<Self> {
        let mut scope = self.company_scope();
        scope.current = Some(crate::company::write_company(self, Some(company))?);
        let mut own = self.clone();
        own.companies = Arc::new(std::sync::Mutex::new(scope));
        Ok(own)
    }

    /// [`Self::working_in`], seeing that company alone: for figures that are
    /// one company's, such as what it has and what it is short of, asked by
    /// somebody who may be in others as well.
    pub fn only_in(&self, company: &str) -> Result<Self> {
        let own = self.working_in(company)?;
        own.restrict_companies(vec![company.to_string()], Some(company.to_string()));
        Ok(own)
    }

    /// The same connection, with a scope of its own, still open. A scheduled
    /// draw must not narrow the machine's handle: the two would share it.
    pub(crate) fn with_its_own_companies(&self) -> Self {
        Self {
            conn: self.conn.clone(),
            namespace: self.namespace.clone(),
            database: self.database.clone(),
            turn: self.turn.clone(),
            door_secret: self.door_secret.clone(),
            clock: self.clock.clone(),
            live: self.live.clone(),
            companies: fresh_scope(),
            company_session: fresh_company_session(),
        }
    }

    /// Sign this request in as the person's company record and keep that
    /// session for the reads that follow (spec 189). The token is not stored:
    /// the sign-in is a `SELECT` of `company_actor`, not a password. The
    /// editor connection stays what writes that share a transaction with
    /// other tables run on.
    pub(crate) async fn attach_company_session(&self, user: &str) -> Result<()> {
        let session = self.own_session().await?;
        session
            .conn()
            .signin(surrealdb::opt::auth::Record {
                namespace: self.namespace.clone(),
                database: self.database.clone(),
                access: crate::company::ACCESS.into(),
                params: serde_json::json!({ "user": user }),
            })
            .await
            .map_err(|err| sign_in::session_error(&err))?;
        session
            .conn()
            .use_ns(&self.namespace)
            .use_db(&self.database)
            .await
            .map_err(AppError::from)?;
        *self
            .company_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(session.conn.shared());
        Ok(())
    }

    /// This handle, with queries running as the person's company session
    /// when one is attached. A handle without one is unchanged: the editor
    /// connection, which bypasses table permissions.
    pub fn company_read(&self) -> Self {
        let conn = self
            .company_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .map_or_else(|| self.conn.clone(), |session| self.conn.over(session));
        Self {
            conn,
            namespace: self.namespace.clone(),
            database: self.database.clone(),
            turn: self.turn.clone(),
            door_secret: self.door_secret.clone(),
            clock: self.clock.clone(),
            live: self.live.clone(),
            companies: self.companies.clone(),
            company_session: fresh_company_session(),
        }
    }

    /// Takes `rows` of this workspace's list-row allowance, for as long as the
    /// page is being read (spec 176).
    ///
    /// The door already bounds how many requests one workspace may have in
    /// flight. That still left a single workspace holding sixteen maximum pages
    /// at once, and each page is copied when it becomes an answer. Sixteen
    /// ordinary pages fit inside the allowance, so a burst of lists is not
    /// slowed; a run of maximum pages waits its turn. The wait is the door's
    /// ten seconds, and a list that waits longer is told the workspace is busy
    /// rather than held for ever.
    pub async fn list_rows(&self, rows: u32) -> Result<tokio::sync::OwnedSemaphorePermit> {
        let held = {
            let mut lists = live_lock(&self.live.list_rows);
            // A workspace nobody is reading keeps nothing: an entry held by
            // nobody has every permit free, and dropping it loses nothing.
            lists.retain(|_, held| Arc::strong_count(held) > 1);
            lists
                .entry(self.database.clone())
                .or_insert_with(|| {
                    Arc::new(tokio::sync::Semaphore::new(
                        crate::page::ROWS_IN_FLIGHT as usize,
                    ))
                })
                .clone()
        };
        // A page larger than the whole allowance takes the allowance and is
        // read on its own, rather than being refused for being large.
        let rows = rows.min(crate::page::ROWS_IN_FLIGHT);
        tokio::time::timeout(Duration::from_secs(10), held.acquire_many_owned(rows))
            .await
            .map_err(|_| AppError::too_many("workspace.busy"))?
            .map_err(|_| AppError::internal("list.rows_closed"))
    }

    /// A session of its own on the same database, for something whose life a
    /// session has to bound: a live query belongs to the session that opened
    /// it, and is only reliably gone when that session is.
    ///
    /// The driver starts a new session by sending the server what the first
    /// one did, who signed in and which database, without waiting for an
    /// answer, so a question asked straight after can reach a session that
    /// does not know its database yet. This one is asked until it does.
    pub async fn own_session(&self) -> Result<Handle> {
        let conn = Surreal::clone(&self.conn);
        let mut attempt = 0u64;
        loop {
            attempt += 1;
            let ready = conn
                .query("INFO FOR DB")
                .await
                .and_then(|response| response.check());
            match ready {
                Ok(_) => break,
                Err(err) if attempt < 20 => {
                    tracing::debug!(
                        attempt,
                        kind = err.kind_str(),
                        code = %crate::error::map_database_error(&err).code,
                        "a new session is not ready yet"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(attempt * 5)).await;
                    // Said again by this session itself, in case what the driver
                    // sent for it arrived out of order.
                    conn.use_ns(&self.namespace)
                        .use_db(&self.database)
                        .await
                        .ok();
                }
                Err(err) => return Err(AppError::from(err)),
            }
        }
        Ok(Handle {
            conn: self.conn.over(Arc::new(conn)),
            namespace: self.namespace.clone(),
            database: self.database.clone(),
            turn: self.turn.clone(),
            door_secret: self.door_secret.clone(),
            clock: self.clock.clone(),
            live: self.live.clone(),
            // The live query is this request's. It sees the companies the
            // door already put on this handle, including a narrowing that
            // happens after the session is opened.
            companies: self.companies.clone(),
            company_session: self.company_session.clone(),
        })
    }

    /// A request reached this workspace. The quiet period is counted from
    /// here, and from when a [`Busy`] drops. A job the server runs for itself
    /// does not call this: that work is not a person asking.
    pub(crate) fn note_request(&self) {
        note_used(&self.live, &self.database);
    }

    /// This workspace has a follow, a bell or a turn until the guard drops.
    pub(crate) fn stay(&self) -> Busy {
        hold(&self.live, &self.database)
    }

    /// A turn for work that must happen one at a time in this database, such
    /// as adding to the audit chain. It covers this process only: another
    /// server, or the command line, still has to be answered with a retry.
    pub(crate) fn turn(&self) -> &Mutex<()> {
        &self.turn
    }

    /// The driver, for a query. Kept narrow on purpose: everything else in the
    /// platform builds on this one accessor.
    pub fn conn(&self) -> &Conn {
        &self.conn
    }

    /// The same handle for one call, which may not write in `modules`
    /// (`Conn`). Everything else the two share.
    pub(crate) fn closed_to(
        &self,
        action: &str,
        modules: std::collections::BTreeSet<String>,
    ) -> Self {
        Self {
            conn: self.conn.closed_to(action, modules),
            ..self.clone()
        }
    }

    /// Which connection this handle shares: the same number for every handle
    /// on one database from one `Db`, so that what is held per connection —
    /// one live query per followed record (`follow.rs`) — is held once.
    pub(crate) fn connection_id(&self) -> usize {
        Arc::as_ptr(&self.conn) as usize
    }

    /// This handle without a hold on its connection (`WeakHandle`). While it
    /// is kept, `connection_id` stays unique: the weak reference keeps the
    /// address from being given to another connection.
    pub(crate) fn downgrade(&self) -> WeakHandle {
        WeakHandle {
            conn: Arc::downgrade(&self.conn),
            namespace: self.namespace.clone(),
            database: self.database.clone(),
            turn: self.turn.clone(),
            door_secret: self.door_secret.clone(),
            clock: self.clock.clone(),
            live: self.live.clone(),
        }
    }

    /// A caller as the door's counts keep them on one day: an HMAC under the
    /// server's secret and the day, so that a count holds no address anybody
    /// with the database can work back, and one caller on two days is two
    /// strangers. A SHA-256 of an IPv4 address alone is undone in minutes by
    /// trying them all (yerly, 2026-10-05).
    /// A tag over a link this server hands out (`shared.rs`): keyed with the
    /// same secret as the door's counts, under a label of its own, so neither
    /// can stand for the other.
    pub(crate) fn link_tag(&self, text: &str) -> Vec<u8> {
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, &self.door_secret[..]);
        let tag = aws_lc_rs::hmac::sign(&key, format!("xlarge/shared-link/v1\0{text}").as_bytes());
        tag.as_ref().to_vec()
    }

    /// A digest a module keeps of something it must recognise and never read
    /// back (spec 129: that one account answered one survey): an HMAC under
    /// the server's secret and a label of the module's own, so that nobody
    /// holding the database can try every account to see whose it is, and no
    /// two labels can stand for each other. It changes when the server's
    /// database password does.
    pub fn keyed_digest(&self, label: &str, text: &str) -> String {
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, &self.door_secret[..]);
        let tag =
            aws_lc_rs::hmac::sign(&key, format!("xlarge/keyed/{label}/v1\0{text}").as_bytes());
        hex::encode(tag.as_ref())
    }

    pub(crate) fn door_digest(&self, day: chrono::NaiveDate, caller: &str) -> String {
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, &self.door_secret[..]);
        let tag = aws_lc_rs::hmac::sign(&key, format!("{day}\0{caller}").as_bytes());
        hex::encode(tag.as_ref())
    }

    /// A check and the write it guards, run as one thing.
    ///
    /// The body is wrapped in `BEGIN … COMMIT` and sent as a single query,
    /// because **separate `query()` calls are separate transactions**. That was
    /// measured, not assumed: `query("BEGIN")` answers `Ok` and does nothing,
    /// the write that follows is already committed when it returns, and the
    /// `COMMIT` is then refused with *Cannot COMMIT without starting a
    /// transaction*. Two callers doing read-decide-write as two calls both
    /// booked the same last seat; as one string, one of them lost.
    ///
    /// So the caller supplies the body and the platform supplies the
    /// `BEGIN`/`COMMIT`. There is nothing here to forget, and a body that tries
    /// to manage its own transaction is refused rather than silently ignored.
    ///
    /// Inside one string `LET` sees writes made earlier in the same
    /// transaction, so a check really can guard the write beside it. Any
    /// failure — a `THROW`, a field `ASSERT`, a unique index, a cast error —
    /// rolls the whole body back.
    ///
    /// The driver also offers `Surreal::begin()`, and this deliberately does
    /// not use it: a statement that fails inside one of those does **not** abort
    /// it, so a caller who does not check every response commits half its work.
    /// Under a hundred concurrent writers it committed one of them against this
    /// form's hundred.
    pub fn guarded(&self, body: impl Into<String>) -> Guarded<'_> {
        Guarded {
            handle: self,
            body: body.into(),
            binds: Vec::new(),
            // Bounded by `worth_another_try`; `attempts` lowers it for a body
            // that must not run as often.
            attempts: u32::MAX,
        }
    }
}
