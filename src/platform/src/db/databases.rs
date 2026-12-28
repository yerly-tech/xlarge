use super::*;

impl Db {
    /// A handle on one tenant's database, as that workspace's own user: what
    /// a request is answered through, and what anything new should use.
    pub async fn tenant(&self, tenant: &TenantId) -> Result<Handle> {
        self.open_database(&tenant.database(), As::Workspace).await
    }

    /// The alert reader on one tenant's database: the session a rule's `SELECT`
    /// runs as. One connection per workspace, signed in once and kept. Writes,
    /// including a notification a rule raises, stay on [`Self::tenant`].
    pub async fn alert(&self, tenant: &TenantId) -> Result<Handle> {
        self.open_database(&tenant.database(), As::Alert).await
    }

    /// The same database as the server itself, for the work a workspace's own
    /// user may not do: making the database, defining its user, taking it out
    /// and putting it back. Named so that its few callers say out loud that
    /// they are stepping outside one workspace.
    pub async fn tenant_as_server(&self, tenant: &TenantId) -> Result<Handle> {
        self.open_database(&tenant.database(), As::Server).await
    }

    /// A handle on the platform database. The server's own bookkeeping, never
    /// a workspace's.
    pub async fn platform(&self) -> Result<Handle> {
        self.open_database(PLATFORM_DB, As::Server).await
    }

    /// Create the database if it does not exist yet, and give it the user a
    /// request signs in as and the alert reader a rule reads as. Idempotent.
    pub async fn define_database(&self, name: &str) -> Result<()> {
        self.open_database(name, As::Server).await?;
        self.define_request_user(name).await?;
        Ok(())
    }

    /// USE DB implicitly creates a level 4 database. Define new databases
    /// first at the level used by upgraded stores. Our migrations fill old
    /// rows under their own events and guards, then tighten the fields.
    /// Level 4 rejects the field definition before that fill can run.
    /// IF NOT EXISTS leaves an existing database's settings alone.
    pub(super) async fn ensure_database(&self, conn: &Surreal<Any>, name: &str) -> Result<()> {
        again_on_conflict(|| async {
            conn.use_ns(&self.namespace).await.map_err(AppError::from)?;
            conn.query("DEFINE DATABASE IF NOT EXISTS $database COMPATIBILITY 3")
                .bind(("database", name.to_owned()))
                .await
                .and_then(|response| response.check())
                .map(|_| ())
                .map_err(AppError::from)
        })
        .await
    }

    /// The password of one workspace's own user: worked out from the server's
    /// own password and the workspace's name, the same way every time, so that
    /// it is never stored, never written down and never travels. Change the
    /// server's password and every workspace's changes with it, which is why
    /// the user is defined again at every boot.
    ///
    /// SHA-256 rather than an HMAC because the product already carries SHA-256
    /// (files are checksummed with it) and this is not a message anybody else
    /// writes: both halves are the server's own, and what is derived never
    /// leaves the server. The pieces are separated by a byte no name holds, so
    /// that two workspaces cannot be given one password by running their names
    /// together.
    pub(super) fn request_password(&self, database: &str) -> Option<String> {
        self.derived_password(b"xlarge/request-user/v1\0", database)
    }

    /// The alert reader's password: the same arithmetic as the request user's,
    /// under its own label, so the two can never sign in as each other. Nothing
    /// is stored but the argon2 hash of this, and nothing new goes in the vault.
    pub(super) fn alert_password(&self, database: &str) -> Option<String> {
        self.derived_password(b"xlarge/alert-reader/v1\0", database)
    }

    fn derived_password(&self, label: &[u8], database: &str) -> Option<String> {
        use sha2::Digest;
        let credentials = self.credentials.as_ref()?;
        let mut hash = sha2::Sha256::new();
        hash.update(label);
        hash.update(credentials.password.as_bytes());
        hash.update(b"\0");
        hash.update(self.namespace.as_bytes());
        hash.update(b"\0");
        hash.update(database.as_bytes());
        Some(hex::encode(hash.finalize()))
    }

    /// Define (or define again) the user a request signs in as, and the alert
    /// reader a rule reads as, inside the database they may see. Nothing
    /// happens on a database the server did not have to sign in to, which is
    /// every test's: there is no user to be, and the confinement is the
    /// rehearsal's to prove.
    ///
    /// `EDITOR` because that is the role that can write rows and apply this
    /// build's schema to its own database while being refused every statement
    /// that reaches outside it. The reader is not that user. It is one record,
    /// and table permissions are what it can see.
    pub async fn define_request_user(&self, database: &str) -> Result<()> {
        if self.request_password(database).is_none() {
            return Ok(());
        }
        // In memory the pooled server connection is the datastore. A fresh
        // `connect` would define these on an empty database the next request
        // never sees. On a server this opens a connection of its own, which is
        // also what a refused sign-in does while the pool lock is held: that
        // path must not call back into `open_database`.
        if self.is_in_memory() {
            let handle = self.open_database(database, As::Server).await?;
            return self.define_users_on(handle.conn(), database).await;
        }
        self.define_on_its_own_connection(database).await
    }

    /// The request user and the alert reader, on a connection opened for this
    /// statement and dropped with it. Not the pooled one: a refused sign-in
    /// calls this while the pool lock is held.
    pub(super) async fn define_on_its_own_connection(&self, database: &str) -> Result<()> {
        let conn = open(
            &self.endpoint,
            &self.namespace,
            self.signing_in(database, As::Server),
        )
        .await?;
        // Each step has the limit the pooled opening gives it.
        let at = &self.endpoint;
        line::in_time(at, self.ensure_database(&conn, database)).await?;
        line::in_time(at, use_database(&conn, &self.namespace, database)).await?;
        line::in_time(at, self.define_users_on(&conn, database)).await
    }

    /// The request user and the alert reader, on a connection that already
    /// holds the datastore. Idempotent: `OVERWRITE` and `UPSERT`, so defining
    /// again after a refused sign-in is the same as defining once.
    pub(super) async fn define_users_on(&self, conn: &Surreal<Any>, database: &str) -> Result<()> {
        let Some(password) = self.request_password(database) else {
            return Ok(());
        };
        let Some(reader_password) = self.alert_password(database) else {
            return Ok(());
        };
        // Written into the statement because `DEFINE USER` does not take a
        // bound parameter (measured on surrealdb 3.2.4: a parse error). What
        // is written is this product's own hex digest, and the database name
        // has already been through `TenantId::parse`.
        define_again_on_conflict(
            conn,
            &format!(
                "DEFINE USER OVERWRITE {REQUEST_USER} ON DATABASE \
                     PASSWORD '{password}' ROLES EDITOR"
            ),
        )
        .await?;
        define_again_on_conflict(
            conn,
            "DEFINE TABLE OVERWRITE alert_reader SCHEMALESS PERMISSIONS NONE",
        )
        .await?;
        define_again_on_conflict(
            conn,
            "DEFINE ACCESS OVERWRITE alert ON DATABASE TYPE RECORD \
                 SIGNIN ( SELECT * FROM alert_reader WHERE crypto::argon2::compare(pass, $pass) ) \
                 DURATION FOR SESSION 12h",
        )
        .await?;
        // The company session signs in through this. Defined here, as the
        // server, because an editor may not run `DEFINE ACCESS` (spec 189).
        // The table it reads is created by the identity schema, which lands
        // after this; the statement is stored and run at sign-in.
        define_again_on_conflict(conn, &crate::company::access_statement()).await?;
        // The hash is bound. The plaintext password is the derived digest and
        // never appears in the statement.
        again_on_conflict(|| {
            let pass = reader_password.clone();
            async move {
                conn.query("UPSERT alert_reader:reader SET pass = crypto::argon2::generate($pass)")
                    .bind(("pass", pass))
                    .await
                    .and_then(|response| response.check())
                    .map(|_| ())
                    .map_err(AppError::from)
            }
        })
        .await
    }

    /// A connection that can take a backup of one database.
    ///
    /// Not pooled: it is opened for the export and closed with it, because a
    /// takeout is rare and a second protocol is not worth keeping warm.
    pub async fn backup(&self, name: &str) -> Result<Handle> {
        let Some(http) = http_twin(&self.endpoint) else {
            return self.open_database(name, As::Server).await;
        };
        let conn = open(&http, &self.namespace, self.signing_in(name, As::Server)).await?;
        use_database(&conn, &self.namespace, name).await?;
        Ok(Handle {
            conn: Arc::new(conn).into(),
            namespace: self.namespace.clone(),
            database: name.to_string(),
            turn: Arc::new(Mutex::new(())),
            door_secret: self.door_secret.clone(),
            clock: self.clock.clone(),
            live: self.live.clone(),
            companies: fresh_scope(),
            company_session: fresh_company_session(),
        })
    }
}
