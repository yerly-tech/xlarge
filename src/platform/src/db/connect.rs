use super::*;

impl Db {
    /// `mem://` for tests, `ws://host:8000` for a server.
    pub async fn connect(
        endpoint: impl Into<String>,
        namespace: impl Into<String>,
    ) -> Result<Self> {
        Self::connect_as(endpoint, namespace, None).await
    }

    /// Connect, signing in as the given user on every connection this opens.
    pub async fn connect_as(
        endpoint: impl Into<String>,
        namespace: impl Into<String>,
        credentials: Option<Credentials>,
    ) -> Result<Self> {
        let endpoint = endpoint.into();
        let namespace = namespace.into();
        // Fail at boot rather than on the first request, and that includes a
        // wrong password: an operator should hear about it while they are
        // still looking at the terminal.
        let probe = open(
            &endpoint,
            &namespace,
            credentials.as_ref().map(SigningIn::Server),
        )
        .await?;
        drop(probe);
        let door_secret = door_secret(credentials.as_ref(), &namespace);
        Ok(Self {
            endpoint,
            namespace,
            credentials,
            pool: Arc::new(Mutex::new(HashMap::new())),
            live: fresh_live(),
            clock: Arc::new(std::sync::RwLock::new(crate::clock::Clock::System)),
            door_secret,
        })
    }

    /// A throwaway in-memory database. One per test.
    pub async fn in_memory() -> Result<Self> {
        Self::connect("mem://", "yerly").await
    }

    /// One handle on a throwaway database that refuses anyone who has not
    /// signed in, the way `deploy/` starts one. A test of a live query's end
    /// needs it: the driver's own cleanup kills from a session that never
    /// signed in, and only a database with authentication on says so.
    #[cfg(test)]
    pub(crate) async fn authenticated_memory() -> Result<Handle> {
        let username = "root".to_string();
        let password = "root".to_string();
        let conn = surrealdb::engine::any::connect((
            "mem://",
            surrealdb::opt::Config::new().user(surrealdb::opt::auth::Root {
                username: username.clone(),
                password: password.clone(),
            }),
        ))
        .await
        .map_err(|err| {
            tracing::error!(
                kind = err.kind_str(),
                code = "db.unreachable",
                "cannot open an authenticated memory database"
            );
            AppError::internal("db.unreachable")
        })?;
        conn.signin(surrealdb::opt::auth::Root { username, password })
            .await
            .map_err(|err| sign_in::sign_in_error(&err))?;
        use_database(&conn, "yerly", "acme").await?;
        Ok(Handle {
            conn: Arc::new(conn),
            namespace: "yerly".into(),
            database: "acme".into(),
            turn: Arc::new(Mutex::new(())),
            door_secret: door_secret(None, "yerly"),
            clock: Arc::new(std::sync::RwLock::new(crate::clock::Clock::System)),
            live: fresh_live(),
            companies: fresh_scope(),
            company_session: fresh_company_session(),
        })
    }

    /// A database at an address nothing listens on, never probed: what a test
    /// of the health check is given, since a server's database can go away
    /// after boot.
    pub fn nowhere() -> Self {
        Self {
            endpoint: "ws://127.0.0.1:9".into(),
            namespace: "yerly".into(),
            credentials: None,
            pool: Arc::new(Mutex::new(HashMap::new())),
            live: fresh_live(),
            clock: Arc::new(std::sync::RwLock::new(crate::clock::Clock::System)),
            door_secret: door_secret(None, "yerly"),
        }
    }

    /// Whether the database answers a question now, within a few seconds.
    /// The company door asks this. `/health` asks [`Self::read_probe`] and
    /// [`Self::write_scratch`] under its own shorter bound.
    pub async fn answers(&self) -> bool {
        matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), self.read_probe()).await,
            Ok(Ok(()))
        )
    }

    /// `RETURN true` on the platform database. The caller supplies the timeout:
    /// a health check must not wait forever on a database that has gone quiet.
    pub async fn read_probe(&self) -> Result<()> {
        let handle = self.platform().await?;
        handle
            .conn()
            .query("RETURN true")
            .await
            .map_err(crate::error::AppError::from)?
            .check()
            .map_err(crate::error::AppError::from)?;
        Ok(())
    }

    /// Overwrite the one scratch row. A database that accepts a read and
    /// refuses a write — full, or read-only — fails here. The same row every
    /// time, so two checks at once cannot grow the table; the second write
    /// replaces the first and both may succeed.
    pub async fn write_scratch(&self) -> Result<()> {
        let handle = self.platform().await?;
        handle
            .conn()
            .query("UPSERT health_scratch:probe SET beat = time::now()")
            .await
            .map_err(crate::error::AppError::from)?
            .check()
            .map_err(crate::error::AppError::from)?;
        Ok(())
    }

    /// The same database, telling time by another clock. Every context opened
    /// on it asks this clock, so a test hands over one fixed instant and
    /// everything downstream agrees on it. Replaces the clock: a clone made
    /// before this call keeps the old one.
    #[must_use]
    pub fn with_clock(mut self, clock: crate::clock::Clock) -> Self {
        self.clock = Arc::new(std::sync::RwLock::new(clock));
        self
    }

    /// Move the clock this database and every clone of it share. A test sets
    /// a fixed instant here after the router has its own clone.
    pub fn set_clock(&self, clock: crate::clock::Clock) {
        *self
            .clock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = clock;
    }

    /// Move the shared clock forward by whole days, and stop it there. A test
    /// walks a trial without sleeping.
    pub fn advance_days(&self, days: i64) {
        let mut guard = self
            .clock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let at = guard.now() + chrono::TimeDelta::days(days);
        *guard = crate::clock::Clock::Fixed(at);
    }

    pub fn clock(&self) -> crate::clock::Clock {
        self.clock
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub(super) fn is_websocket(&self) -> bool {
        self.endpoint.starts_with("ws://") || self.endpoint.starts_with("wss://")
    }

    /// A peer can stop after checkout. Bound silence without imposing a
    /// short deadline on a healthy long-running operation. Once started,
    /// the work may have committed, even if its future is dropped.
    pub async fn while_connected<T>(&self, work: impl Future<Output = T>) -> Result<T> {
        if !self.is_websocket() {
            return Ok(work.await);
        }
        let lost = async {
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if !self.answers().await {
                    return AppError::busy("db.outcome_unknown");
                }
            }
        };
        tokio::select! {
            result = work => Ok(result),
            err = lost => Err(err),
        }
    }

    /// Whether this database lives only in this process. An in-memory database
    /// is empty at every boot and thrown away at exit, so the few places that
    /// may set themselves up rather than refuse are allowed to ask.
    pub fn is_in_memory(&self) -> bool {
        self.endpoint.starts_with("mem")
    }
}
