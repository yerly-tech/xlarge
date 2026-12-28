use super::line::{Answer, Heard, in_time};
use super::sign_in::sign_in;
use super::*;

impl Db {
    /// Let go of every connection this server keeps to one database, once the
    /// database is gone. Kept, a removed sandbox's connection stayed open for
    /// as long as the server ran, and a demo that made and swept sandboxes all
    /// day grew them without end (the phase-3 audit).
    pub async fn forget(&self, name: &str) {
        self.pool
            .lock()
            .await
            .retain(|(database, _), _| database != name);
        live_lock(&self.live.last_used).remove(name);
        live_lock(&self.live.listeners).remove(name);
    }

    /// Drop pooled connections to tenant databases that have had no request,
    /// follow, bell or turn for `quiet_for`. An in-memory database is left
    /// alone: there each connection is the datastore, and dropping it would
    /// drop the rows. Returns the database names whose pool entries went.
    ///
    /// Does not ask the allocator for pages: the idle sweep calls
    /// [`crate::door::forget_counts`] first, then [`Self::release_if_quiet`],
    /// so the last COUNTED handle is gone before anything is asked (spec 151).
    ///
    /// The live map is read and released before the pool is locked. The other
    /// way round deadlocks with `forget`, which locks the pool first.
    pub async fn reap_idle(&self, quiet_for: Duration) -> Vec<String> {
        if self.is_in_memory() {
            return Vec::new();
        }
        let names = self.quiet_names(quiet_for);
        if !names.is_empty() {
            let mut pool = self.pool.lock().await;
            pool.retain(|(database, _), _| !names.iter().any(|name| name == database));
        }
        names
    }

    pub(super) fn quiet_names(&self, quiet_for: Duration) -> Vec<String> {
        let used = live_lock(&self.live.last_used);
        let listeners = live_lock(&self.live.listeners);
        quiet_databases(&used, &listeners, Instant::now(), quiet_for)
    }

    /// Hand unused pages back when every known workspace is quiet. A job may
    /// open a connection after one sweep and drop it before the next, so a
    /// quiet server asks on each sweep, not once. Nothing is asked at boot,
    /// before any workspace has been opened. Returns whether it asked.
    ///
    /// The idle sweep calls this only after [`crate::door::forget_counts`] has
    /// dropped the last COUNTED handle of the databases just reaped (spec 151).
    pub fn release_if_quiet(&self, quiet_for: Duration) -> bool {
        let used = live_lock(&self.live.last_used);
        let listeners = live_lock(&self.live.listeners);
        let tenants: Vec<&String> = used.keys().filter(|name| name.starts_with("t_")).collect();
        if tenants.is_empty() {
            return false;
        }
        let now = Instant::now();
        let busy = tenants.iter().any(|name| {
            listeners.get(*name).copied().unwrap_or(0) > 0
                || used
                    .get(*name)
                    .is_some_and(|at| now.saturating_duration_since(*at) < quiet_for)
        });
        drop(used);
        drop(listeners);
        if busy {
            return false;
        }
        let bytes = release_unused_pages();
        let (in_use, reserved) = allocator_held();
        // A quiet server asks on every sweep. Zero bytes is the usual answer
        // on this allocator, and an info line each sweep would run all day.
        if bytes > 0 {
            tracing::info!(bytes, in_use, reserved, "unused pages were handed back");
        } else {
            tracing::debug!(bytes, in_use, reserved, "unused pages were handed back");
        }
        true
    }

    /// How many databases this server keeps a connection to, which a test or
    /// a rehearsal counts.
    pub async fn pooled(&self) -> usize {
        let pool = self.pool.lock().await;
        let mut databases: Vec<&String> = pool.keys().map(|(database, _)| database).collect();
        databases.sort();
        databases.dedup();
        databases.len()
    }

    /// Whether this server still holds a pooled connection to one database.
    pub async fn pooled_has(&self, database: &str) -> bool {
        self.pool
            .lock()
            .await
            .keys()
            .any(|(name, _)| name == database)
    }

    /// A follow, a bell or a turn is still holding this workspace.
    pub fn held(&self, database: &str) -> bool {
        live_lock(&self.live.listeners)
            .get(database)
            .copied()
            .unwrap_or(0)
            > 0
    }

    /// Drop pooled connections to one database, and leave the idle clock
    /// and any Busy guard where they are. The job loop uses this after a
    /// pass so an idle workspace is not kept pooled until the next sweep
    /// (spec 151).
    ///
    /// An in-memory database is left alone. There each connection is the
    /// datastore, and dropping it drops the rows: the next request opens an
    /// empty one and the database answers NotFound. The idle sweep already
    /// refuses to reap one (`reap_idle`). `just e2e` starts on `mem://`.
    pub async fn unpool(&self, name: &str) {
        if self.is_in_memory() {
            return;
        }
        self.pool
            .lock()
            .await
            .retain(|(database, _), _| database != name);
    }

    /// One datastore per database name, opened once and kept.
    ///
    /// In memory this means each database is its own datastore, which is not
    /// how a server works but is closer to it than a shared session would be:
    /// in both cases a handle can only ever see the database it was opened for,
    /// which is the property the whole design rests on. When the server does
    /// sign in, the workspace user and the alert reader are further sessions
    /// on that same datastore: a second `connect("mem://")` would be empty.
    pub(super) async fn open_database(&self, name: &str, who: As) -> Result<Handle> {
        // Who is part of the key only when there is somebody to be. A database
        // the server never had to sign in to has one connection whoever asks:
        // in memory each connection is its own datastore, and two of them for
        // one workspace would be two workspaces.
        let role = self.as_whoever(who);
        if self.is_websocket() {
            return Box::pin(self.websocket(name, role)).await;
        }
        let key = (name.to_string(), role);
        let mut pool = self.pool.lock().await;
        if let Some((conn, turn, _)) = pool.get(&key) {
            let handle = self.assembled(name, conn.clone(), turn.clone());
            drop(pool);
            // An HTTP session can expire even while its workspace stays busy.
            // Probe before handing it out so we never replay a caller's write.
            if self.credentials.is_some()
                && (self.endpoint.starts_with("http://") || self.endpoint.starts_with("https://"))
                && let Err(err) = handle
                    .conn
                    .query("RETURN true")
                    .await
                    .and_then(|r| r.check())
            {
                return self.recover_http_session(handle, role, err).await;
            }
            return Ok(handle);
        }
        if self.credentials.is_some() && self.is_in_memory() && role != As::Server {
            return self.session_on_the_datastore(&mut pool, name, role).await;
        }
        let conn = self.new_connection(name, role).await?;
        let conn = Arc::new(conn);
        // The turn is the database's, not the user's: two handles on the same
        // database take their turns in order whoever they signed in as.
        let turn = shared_turn(&pool, name);
        pool.insert(key, (conn.clone(), turn.clone(), Heard::now()));
        Ok(self.assembled(name, conn, turn))
    }

    async fn new_connection(&self, name: &str, role: As) -> Result<Surreal<Any>> {
        let conn = match open(&self.endpoint, &self.namespace, self.signing_in(name, role)).await {
            Ok(conn) => conn,
            // No user of its own yet, or one made with a password the server
            // no longer has: a database from an older build, one just put back
            // from a takeout, or a server whose password was changed. Defined
            // again here, and tried once more, so that an operator who rotates
            // the password does not have to know about any of this. Memory
            // never reaches this arm: its sessions share the server connection,
            // and defining them takes the pool lock this function already holds.
            Err(err)
                if matches!(role, As::Workspace | As::Alert)
                    && err.code == "db.refused_sign_in"
                    && !self.is_in_memory() =>
            {
                self.define_on_its_own_connection(name).await?;
                let conn =
                    open(&self.endpoint, &self.namespace, self.signing_in(name, role)).await?;
                tracing::info!(
                    database = name,
                    ?role,
                    "a refused sign-in was defined again"
                );
                conn
            }
            Err(err) => return Err(err),
        };
        if role == As::Server {
            in_time(&self.endpoint, self.ensure_database(&conn, name)).await?;
        }
        in_time(&self.endpoint, use_database(&conn, &self.namespace, name)).await?;
        Ok(conn)
    }

    /// The WebSocket router waits inside reconnect, and a failed replay
    /// permanently poisons that session (surrealdb 4.1.5, remote/ws/native.rs
    /// 207-237 and remote/ws/mod.rs 931-940). So a connection that has not
    /// answered for a while is asked something harmless first (`line.rs`), and
    /// the caller's operation is never replayed.
    async fn websocket(&self, name: &str, role: As) -> Result<Handle> {
        let arrived = Instant::now();
        let key = (name.to_owned(), role);
        let cached = self.pool.lock().await.get(&key).cloned();
        if let Some(line) = &cached {
            match self.ask(line).await {
                Answer::Heard => return Ok(self.assembled(name, line.0.clone(), line.1.clone())),
                Answer::Broken => {
                    tracing::warn!(
                        database = name,
                        ?role,
                        "replacing a failed database session"
                    );
                }
                // The server is gone, and every connection to it with it.
                Answer::Refused => {
                    self.pool.lock().await.clear();
                    return Err(AppError::busy("db.unreachable"));
                }
                Answer::Silent => {
                    // Don't let a late answer evict somebody else's replacement.
                    let mut pool = self.pool.lock().await;
                    if pool
                        .get(&key)
                        .is_some_and(|now| Arc::ptr_eq(&now.0, &line.0))
                    {
                        pool.remove(&key);
                    }
                    return Err(AppError::busy("db.unreachable"));
                }
            }
        }

        // Serialize sign-in and possible user repair for this role alone.
        // Neither a frozen peer nor an expensive sign-in owns the pool.
        let opening = {
            let mut openings = live_lock(&self.live.opening);
            openings.retain(|_, gate| gate.strong_count() != 0);
            let slot = openings.entry(key.clone()).or_default();
            slot.upgrade().unwrap_or_else(|| {
                let gate = Arc::new(Mutex::new(None));
                *slot = Arc::downgrade(&gate);
                gate
            })
        };
        let mut failed = opening.lock().await;
        if let Some(now) = self.pool.lock().await.get(&key)
            && cached
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(&now.0, &old.0))
        {
            return Ok(self.assembled(name, now.0.clone(), now.1.clone()));
        }
        // Somebody else tried while this one waited, and nobody answered.
        if failed.is_some_and(|at| at >= arrived) {
            return Err(AppError::busy("db.unreachable"));
        }
        let conn = self.new_connection(name, role).await.map_err(|err| {
            if err.code == "db.unreachable" {
                *failed = Some(Instant::now());
            }
            if err.code == "db.refused_sign_in" {
                AppError::busy("db.refused_sign_in")
            } else {
                err
            }
        })?;
        let conn = Arc::new(conn);
        let mut pool = self.pool.lock().await;
        let turn = shared_turn(&pool, name);
        pool.insert(key, (conn.clone(), turn.clone(), Heard::now()));
        Ok(self.assembled(name, conn, turn))
    }

    /// Start without the expired HTTP bearer token. Keep the database's turn
    /// and replace only the session that failed, even on simultaneous checkouts.
    pub(super) async fn recover_http_session(
        &self,
        handle: Handle,
        role: As,
        err: surrealdb::Error,
    ) -> Result<Handle> {
        use surrealdb::types::{AuthError, NotAllowedError};

        if !matches!(
            err.not_allowed_details(),
            Some(NotAllowedError::Auth(
                AuthError::SessionExpired | AuthError::TokenExpired
            ))
        ) && err.message() != "The session has expired"
        {
            return Err(sign_in::session_error(&err));
        }
        let name = &handle.database;
        let mut pool = self.pool.lock().await;
        let Some((conn, turn, _)) = pool.get_mut(&(name.clone(), role)) else {
            return Err(sign_in::session_error(&err));
        };
        if Arc::ptr_eq(conn, &handle.conn) {
            let fresh = open(&self.endpoint, &self.namespace, self.signing_in(name, role)).await?;
            use_database(&fresh, &self.namespace, name).await?;
            *conn = Arc::new(fresh);
        }
        Ok(self.assembled(name, conn.clone(), turn.clone()))
    }

    /// The workspace user or the alert reader, as a session on the server's
    /// connection. Holds the pool lock for the whole call and does not open
    /// the database again: `define_request_user` would take that lock itself.
    async fn session_on_the_datastore(
        &self,
        pool: &mut HashMap<(String, As), Pooled>,
        name: &str,
        role: As,
    ) -> Result<Handle> {
        let server = self.server_on_the_datastore(pool, name).await?;
        let session = match self.sign_a_session(&server, name, role).await {
            Ok(session) => session,
            Err(err) if err.code == "db.refused_sign_in" => {
                self.define_users_on(server.conn(), name).await?;
                let session = self.sign_a_session(&server, name, role).await?;
                tracing::info!(
                    database = name,
                    ?role,
                    "a refused sign-in was defined again"
                );
                session
            }
            Err(err) => return Err(err),
        };
        pool.insert(
            (name.to_string(), role),
            (session.conn.clone(), session.turn.clone(), Heard::now()),
        );
        Ok(session)
    }

    /// The server's pooled connection, opened here when this is the first
    /// session on the datastore. The caller holds the pool lock.
    async fn server_on_the_datastore(
        &self,
        pool: &mut HashMap<(String, As), Pooled>,
        name: &str,
    ) -> Result<Handle> {
        let key = (name.to_string(), As::Server);
        if let Some((conn, turn, _)) = pool.get(&key) {
            return Ok(self.assembled(name, conn.clone(), turn.clone()));
        }
        let conn = open(
            &self.endpoint,
            &self.namespace,
            self.signing_in(name, As::Server),
        )
        .await?;
        self.ensure_database(&conn, name).await?;
        use_database(&conn, &self.namespace, name).await?;
        let conn = Arc::new(conn);
        let turn = shared_turn(pool, name);
        pool.insert(key, (conn.clone(), turn.clone(), Heard::now()));
        Ok(self.assembled(name, conn, turn))
    }

    /// A new session on `server`, signed in as `role`. The clone is asked
    /// `INFO FOR DB` while it is still the server, because a record user is
    /// not granted that, and a failed sign-in is left on this clone so the
    /// caller can try a fresh one.
    async fn sign_a_session(&self, server: &Handle, name: &str, role: As) -> Result<Handle> {
        let session = server.own_session().await?;
        if let Some(signing) = self.signing_in(name, role) {
            sign_in(session.conn(), &self.namespace, &self.endpoint, &signing).await?;
            use_database(session.conn(), &self.namespace, name).await?;
        }
        Ok(session)
    }

    fn assembled(&self, database: &str, conn: Arc<Surreal<Any>>, turn: Arc<Mutex<()>>) -> Handle {
        Handle {
            conn,
            namespace: self.namespace.clone(),
            database: database.to_string(),
            turn,
            door_secret: self.door_secret.clone(),
            clock: self.clock.clone(),
            live: self.live.clone(),
            companies: fresh_scope(),
            company_session: fresh_company_session(),
        }
    }
}

/// The turn every session on one database shares, or a new one when this is
/// the first.
fn shared_turn(pool: &HashMap<(String, As), Pooled>, name: &str) -> Arc<Mutex<()>> {
    pool.iter()
        .find(|((database, _), _)| database == name)
        .map_or_else(
            || Arc::new(Mutex::new(())),
            |(_, (_, turn, _))| turn.clone(),
        )
}

impl Db {
    /// How a connection on one database signs in: as the server, or as that
    /// database's own user. Nothing at all when the server itself never had to
    /// sign in, which is every in-memory database.
    /// The role a handle really gets: what was asked for when the server signs
    /// in at all, and the server's own otherwise.
    fn as_whoever(&self, who: As) -> As {
        if self.credentials.is_some() {
            who
        } else {
            As::Server
        }
    }

    pub(super) fn signing_in(&self, database: &str, who: As) -> Option<SigningIn<'_>> {
        let credentials = self.credentials.as_ref()?;
        match who {
            As::Server => Some(SigningIn::Server(credentials)),
            As::Workspace => Some(SigningIn::Workspace {
                database: database.to_string(),
                password: self.request_password(database)?,
            }),
            As::Alert => Some(SigningIn::Alert {
                database: database.to_string(),
                password: self.alert_password(database)?,
            }),
        }
    }
}
