use super::*;

/// What `open` is told to do about signing in.
pub(super) enum SigningIn<'a> {
    Server(&'a Credentials),
    Workspace { database: String, password: String },
    Alert { database: String, password: String },
}

/// The HTTP address of the same server, for the one job WebSocket cannot do.
///
/// The driver takes a backup over the local engine and over HTTP only; a
/// WebSocket connection answers "backups are not supported on this
/// architecture", which turns a tenant takeout into a message an operator can
/// do nothing about. Everything else keeps using the connection it was given.
pub(super) fn http_twin(endpoint: &str) -> Option<String> {
    let (scheme, rest) = match endpoint.strip_prefix("ws://") {
        Some(rest) => ("http://", rest),
        None => ("https://", endpoint.strip_prefix("wss://")?),
    };
    // `ws://host:8000/rpc` and `ws://host:8000` name the same server.
    let rest = rest.strip_suffix("/rpc").unwrap_or(rest);
    Some(format!("{scheme}{rest}"))
}

pub(super) async fn open(
    endpoint: &str,
    namespace: &str,
    signing_in: Option<SigningIn<'_>>,
) -> Result<Surreal<Any>> {
    // An in-memory engine starts with authentication off unless the root user
    // is named at connect (`surrealdb` 3.3.5, `LocalConfig::root`). With it
    // off, an anonymous session skips table permissions
    // (`should_check_perms`), so a test cannot tell a grant from a bypass.
    // The spec 177 measurements (`tests/roleless_user.rs`,
    // `tests/record_access.rs`) sign into `mem://` as root, and this gives
    // that engine the root user a server already has. A `ws://` server
    // already has its own root user; naming one here would not create it.
    let conn = match signing_in {
        Some(SigningIn::Server(credentials))
            if credentials.level == Level::Root && endpoint.starts_with("mem") =>
        {
            surrealdb::engine::any::connect((
                endpoint,
                surrealdb::opt::Config::new().user(surrealdb::opt::auth::Root {
                    username: credentials.username.clone(),
                    password: credentials.password.clone(),
                }),
            ))
            .await
        }
        _ => {
            let connected = line::in_time(endpoint, async {
                Ok(surrealdb::engine::any::connect(endpoint).await)
            });
            connected.await?
        }
    }
    .map_err(|err| {
        tracing::error!(
            %endpoint,
            kind = err.kind_str(),
            code = "db.unreachable",
            "cannot reach the database"
        );
        AppError::busy("db.unreachable")
    })?;
    if let Some(signing_in) = signing_in {
        line::in_time(endpoint, sign_in(&conn, namespace, endpoint, &signing_in)).await?;
    }
    Ok(conn)
}

/// Both pool paths redefine users on db.refused_sign_in. SurrealDB 4.1.3
/// reports storage failures as Connection or Internal, depending on whether
/// the operation can be retried. A missing record access method also comes
/// back as Internal, with no structured detail (iam::Error::AccessNotFound).
pub(super) fn sign_in_error(err: &surrealdb::Error) -> AppError {
    if err.is_not_allowed()
        || err.is_not_found()
        || (err.is_internal() && err.message() == "The access method does not exist")
    {
        AppError::internal("db.refused_sign_in")
    } else {
        session_error(err)
    }
}

/// Company sessions have no password to repair. Preserve their normal
/// database errors and report the same outages as the pooled connections.
pub(super) fn session_error(err: &surrealdb::Error) -> AppError {
    if err.is_connection() || err.is_internal() {
        AppError::busy("db.unreachable")
    } else {
        crate::error::from_database_error(err)
    }
}

/// Sign `conn` in as `signing_in`. A refusal is `db.refused_sign_in` and
/// nothing else: the log says who, and never which half of the credentials
/// was wrong. A workspace user or the alert reader being refused is ordinary
/// — a database from an older build, one just restored, a rotated password —
/// and the caller defines them again and tries once.
pub(super) async fn sign_in(
    conn: &Surreal<Any>,
    namespace: &str,
    endpoint: &str,
    signing_in: &SigningIn<'_>,
) -> Result<()> {
    let (who, signed) = match signing_in {
        SigningIn::Server(credentials) => (
            credentials.username.clone(),
            match credentials.level {
                Level::Root => conn
                    .signin(surrealdb::opt::auth::Root {
                        username: credentials.username.clone(),
                        password: credentials.password.clone(),
                    })
                    .await
                    .map(|_| ()),
                Level::Namespace => conn
                    .signin(surrealdb::opt::auth::Namespace {
                        namespace: namespace.to_string(),
                        username: credentials.username.clone(),
                        password: credentials.password.clone(),
                    })
                    .await
                    .map(|_| ()),
            },
        ),
        SigningIn::Workspace { database, password } => (
            format!("{REQUEST_USER} on {database}"),
            conn.signin(surrealdb::opt::auth::Database {
                namespace: namespace.to_string(),
                database: database.clone(),
                username: REQUEST_USER.to_string(),
                password: password.clone(),
            })
            .await
            .map(|_| ()),
        ),
        SigningIn::Alert { database, password } => (
            format!("alert reader on {database}"),
            conn.signin(surrealdb::opt::auth::Record {
                namespace: namespace.to_string(),
                database: database.clone(),
                access: ALERT_ACCESS.to_string(),
                params: serde_json::json!({ "pass": password }),
            })
            .await
            .map(|_| ()),
        ),
    };
    signed.map_err(|err| {
        let failure = sign_in_error(&err);
        if failure.code != "db.refused_sign_in" {
            tracing::error!(
                %endpoint,
                kind = err.kind_str(),
                code = %failure.code,
                "database sign-in failed"
            );
            return failure;
        }
        match signing_in {
            SigningIn::Server(_) => {
                tracing::error!(
                    %endpoint,
                    user = who,
                    kind = err.kind_str(),
                    code = "db.refused_sign_in",
                    "the database refused to let the server sign in"
                );
            }
            SigningIn::Workspace { .. } => {
                tracing::debug!(
                    %endpoint,
                    user = who,
                    kind = err.kind_str(),
                    code = "db.refused_sign_in",
                    "a workspace's own user was refused; it will be defined again"
                );
            }
            SigningIn::Alert { .. } => {
                tracing::debug!(
                    %endpoint,
                    user = who,
                    kind = err.kind_str(),
                    code = "db.refused_sign_in",
                    "the alert reader was refused; it will be defined again"
                );
            }
        }
        failure
    })
}
