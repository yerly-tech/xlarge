//! What the server reads before it serves anything (spec 087): the log's filter, the health check, the database's settings and the password from a file, the clock, the files' store, and the hint a refusal at the terminal ends with.

use super::*;

#[cfg(test)]
mod a_health_check {
    use std::io::{Read, Write};

    /// A server on the loopback that answers one request with `reply`.
    fn answering(reply: &'static str) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut asked = [0u8; 256];
                let _ = stream.read(&mut asked);
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        port
    }

    /// Healthy when `/health` answers ok, and not when it answers anything
    /// else or nothing listens: what the container's health check says to the
    /// host's watchdog.
    #[test]
    fn says_healthy_only_when_the_server_answers_ok() {
        let fine = answering("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        super::health(fine).expect("a server that answers ok");
        let failing = answering("HTTP/1.1 503 Service Unavailable\r\n\r\nbusy");
        let refused = super::health(failing).expect_err("a server that is not well");
        assert_eq!(refused.code, "server.not_healthy");
        let nobody = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("a port")
            .local_addr()
            .expect("an address")
            .port();
        assert!(super::health(nobody).is_err(), "nothing listens there");
    }
}

#[cfg(test)]
mod a_password_from_a_file {
    /// A password read from a container's secret file, without the line the
    /// file ends with; one given twice, or a file that holds nothing or is not
    /// there, refused without saying what it holds (spec 006).
    #[test]
    fn is_the_file_s_one_line_and_never_two_passwords() {
        let dir = std::env::temp_dir().join(format!("xlarge-pass-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let file = dir.join("db_password");
        std::fs::write(&file, "s3cret-value\n").expect("written");
        assert_eq!(
            super::password_of(None, Some(&file)).expect("read"),
            Some("s3cret-value".to_string())
        );
        assert_eq!(
            super::password_of(Some("typed"), None).expect("given"),
            Some("typed".to_string())
        );
        assert_eq!(super::password_of(None, None).expect("none"), None);
        let twice = super::password_of(Some("typed"), Some(&file)).expect_err("two passwords");
        assert_eq!(twice.code, "db.two_passwords");
        std::fs::write(&file, "\n").expect("written");
        let empty = super::password_of(None, Some(&file)).expect_err("an empty file");
        assert_eq!(empty.code, "db.password_file_unreadable");
        assert!(!format!("{empty:?}").contains("s3cret"));
        let missing = super::password_of(None, Some(&dir.join("nothing"))).expect_err("no file");
        assert_eq!(missing.code, "db.password_file_unreadable");
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// What is logged: `RUST_LOG` when it is set, `info` otherwise — and never
/// the targets where a library writes what was sent to a model or what came
/// back (spec 033, `agents::NEVER_LOGGED`), whatever `RUST_LOG` says.
pub(crate) fn log_filter(
    asked: Option<&str>,
) -> impl tracing_subscriber::Layer<tracing_subscriber::Registry> {
    use tracing_subscriber::Layer;
    use tracing_subscriber::filter::{LevelFilter, Targets};

    let env = asked
        .and_then(|asked| tracing_subscriber::EnvFilter::try_new(asked).ok())
        .unwrap_or_else(|| "info".into());
    // An EnvFilter directive for a child target would override a parent's
    // `off`. Keep the exclusions independent of every operator directive.
    let mut allowed = Targets::new().with_default(LevelFilter::TRACE);
    for target in xlarge_platform::agents::NEVER_LOGGED {
        allowed = allowed.with_target(target, LevelFilter::OFF);
    }
    env.and_then(allowed)
}

/// Whether the server on this machine answers `/health` with `ok`: a plain
/// request over the loopback. Connecting waits three seconds. Reading waits
/// eight, long enough for `/health` to finish a read and a scratch write and
/// still send 503 when it cannot serve. The container healthcheck allows
/// ten. The hosted server's watchdog writes to somebody when a container
/// turns unhealthy, and a server that listens and answers nothing is the
/// case that needs it.
pub(crate) fn health(port: u16) -> Result<()> {
    use std::io::{Read, Write};
    use std::time::Duration;
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let asked = || -> std::io::Result<String> {
        let mut stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
        stream.set_read_timeout(Some(Duration::from_secs(8)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        stream
            .write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut answer = String::new();
        stream.take(4096).read_to_string(&mut answer)?;
        Ok(answer)
    };
    match asked() {
        Ok(answer)
            if (answer.starts_with("HTTP/1.1 200") || answer.starts_with("HTTP/1.0 200"))
                && answer.trim_end().ends_with("ok") =>
        {
            Ok(())
        }
        _ => Err(AppError::new("server.not_healthy").with("port", port.to_string())),
    }
}

/// Everything needed to reach the database, taken out of the command line
/// before the command itself is taken apart.
pub(crate) struct DbSettings {
    endpoint: String,
    namespace: String,
    credentials: Option<xlarge_platform::db::Credentials>,
    clock: xlarge_platform::clock::Clock,
}

impl DbSettings {
    pub(crate) fn read(cli: &Cli) -> Result<Self> {
        let password = password_of(cli.db_pass.as_deref(), cli.db_pass_file.as_deref())?;
        let credentials = match (&cli.db_user, &password) {
            (Some(username), Some(password)) => Some(xlarge_platform::db::Credentials {
                username: username.clone(),
                password: password.clone(),
                level: match cli.db_level.as_str() {
                    "namespace" | "ns" => xlarge_platform::db::Level::Namespace,
                    "root" => xlarge_platform::db::Level::Root,
                    other => {
                        return Err(AppError::new("db.unknown_level").with("level", other));
                    }
                },
            }),
            (None, None) => None,
            // Half a set of credentials is a mistake, not a choice.
            _ => return Err(AppError::new("db.credentials_incomplete")),
        };
        Ok(Self {
            endpoint: cli.db.clone(),
            namespace: cli.namespace.clone(),
            credentials,
            clock: clock_setting(cli.clock_days_ahead, !cfg!(debug_assertions))?,
        })
    }
}

/// The database password, from the environment or from a file, never both.
///
/// A file is how a container is given it (spec 006): a password on the
/// database's command line was in the server's process list for every user to
/// read. The line the file ends with is not part of the password. The error
/// names the file and never what it holds.
pub(crate) fn password_of(
    given: Option<&str>,
    file: Option<&std::path::Path>,
) -> Result<Option<String>> {
    match (given, file) {
        (Some(_), Some(_)) => Err(AppError::new("db.two_passwords")),
        (Some(password), None) => Ok(Some(password.to_string())),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path).map_err(|_| {
                AppError::new("db.password_file_unreadable").with("path", path.display())
            })?;
            let password = text.trim_end_matches(['\n', '\r']).to_string();
            if password.is_empty() {
                return Err(
                    AppError::new("db.password_file_unreadable").with("path", path.display())
                );
            }
            Ok(Some(password))
        }
        (None, None) => Ok(None),
    }
}

/// The database, signed in to as whoever the operator said.
pub(crate) async fn connect(settings: &DbSettings) -> Result<Db> {
    Ok(Db::connect_as(
        &settings.endpoint,
        &settings.namespace,
        settings.credentials.clone(),
    )
    .await?
    .with_clock(settings.clock.clone()))
}

/// The clock this server tells time by: the wall's, or — in a development
/// build a rehearsal drives — the wall's a number of days ahead.
///
/// A release build refuses anything else. A server that believed it was next
/// month would let an expired lot out and call a lapsed calibration current,
/// and the one way to be sure that never happens in production is that the
/// production binary cannot be told to.
pub(crate) fn clock_setting(
    days_ahead: i64,
    release: bool,
) -> Result<xlarge_platform::clock::Clock> {
    if days_ahead == 0 {
        return Ok(xlarge_platform::clock::Clock::System);
    }
    if release {
        return Err(AppError::new("server.clock_ahead_in_a_release_build").with("days", days_ahead));
    }
    tracing::warn!(
        days = days_ahead,
        "this server's clock runs ahead of the wall; a rehearsal, never production"
    );
    Ok(xlarge_platform::clock::Clock::days_ahead(days_ahead))
}

/// Where this server keeps files: a bucket if one was named, a folder if not.
///
/// One interface either way, decided once here. Nothing below this line knows
/// which it got, which is what lets a self-hoster run with a disk and a hosted
/// tenant run with a bucket from the same binary.
pub(crate) fn files_of(cli: &Cli) -> Result<Store> {
    match &cli.bucket {
        Some(bucket) => {
            let store = Store::s3(bucket, &cli.bucket_region, cli.bucket_endpoint.as_deref())?;
            tracing::info!(bucket, "files are kept in a bucket");
            Ok(store)
        }
        None => {
            let store = Store::folder(&cli.files)?;
            tracing::info!(path = cli.files, "files are kept in a folder");
            Ok(store)
        }
    }
}

/// One line of advice for the refusals an operator meets most. The code is the
/// contract and does not change; this is the sentence that saves a search.
pub(crate) fn hint(err: &AppError) -> Option<String> {
    let tenant = err.params.get("tenant").map_or("<key>", String::as_str);
    match err.code.as_str() {
        "tenant.not_found" => Some(format!(
            "no tenant by that name. Register it: xlarge-server admin tenant create --tenant {tenant}"
        )),
        "files.folder_not_writable" => Some(format!(
            "the user this server runs as cannot write to {}. In Docker: \
             docker compose -f deploy/docker-compose.yml run --rm --user root server \
             chown -R xlarge {}",
            err.params.get("path").map_or("the file folder", String::as_str),
            err.params.get("path").map_or("/srv/xlarge/files", String::as_str),
        )),
        "tenant.not_served" => Some(format!(
            "this tenant is not open. Reopen it: xlarge-server admin tenant state --tenant {tenant} --to active"
        )),
        // The words a screen would say, in the terminal's language.
        "tenant.deleted" | "esign.no_key" | "esign.seal_wrong_key" | "esign.seal_unfinished" => {
            let words = crate::modules::dictionary("en").ok()?;
            Some(words[err.code.as_str()].as_str()?.to_string())
        }
        "tenant.illegal_transition" => {
            Some("a tenant cannot move that way. xlarge-server admin tenant list shows where it is".into())
        }
        "audit.changed" | "audit.broken" => Some(
            "the record of what happened does not add up. Take a copy of the database \
             before anything else is written to it"
                .into(),
        ),
        "server.no_web_client" => Some(
            "XLARGE_WEB names a folder with no index.html in it. Build the client with `npm run build` in src/apps/web and point it at the dist folder, or leave it unset"
                .into(),
        ),
        "db.refused_sign_in" => Some(
            "the database refused the server's user. Check XLARGE_DB_USER, XLARGE_DB_PASS and XLARGE_DB_LEVEL"
                .into(),
        ),
        "db.not_permitted" => Some(
            "the database would not let the server do that. It needs to sign in: set XLARGE_DB_USER and XLARGE_DB_PASS"
                .into(),
        ),
        "server.clock_ahead_in_a_release_build" => Some(
            "XLARGE_CLOCK_DAYS_AHEAD is for rehearsals on a development build. Unset it"
                .into(),
        ),
        "server.company_model_scripted_refused" => Some(
            "XLARGE_COMPANY_MODEL=scripted is for a development build. Unset it, or use on with a provider"
                .into(),
        ),
        "server.company_model_scripted_localhost" => Some(
            "XLARGE_COMPANY_MODEL=scripted only accepts an address on this machine, or none. \
             Unset XLARGE_COMPANY_MODEL_URL, or point it at 127.0.0.1, localhost, or [::1]"
                .into(),
        ),
        "server.guard_testing_refused" => Some(
            "XLARGE_GUARD=testing is for a development build and the browser walks. \
             Unset it, or set it to on"
                .into(),
        ),
        "server.guard_on_or_off" => {
            Some("XLARGE_GUARD takes on, or testing in a development build".into())
        }
        "server.min_free_mb" => Some(
            "XLARGE_MIN_FREE_MB is a whole number of megabytes, or 0 to lift the floor. Unset is 256"
                .into(),
        ),
        "server.mailbox_inside" => Some(
            "XLARGE_MAILBOX_INSIDE names each mail server inside the network as host:port, \
             separated by commas: localhost:143, mail.internal:993"
                .into(),
        ),
        "db.credentials_incomplete" => {
            Some("set both XLARGE_DB_USER and XLARGE_DB_PASS, or neither".into())
        }
        "identity.no_session" => Some("sign in first: the request carried no session token".into()),
        "identity.user_not_found" => {
            Some("no such person here. xlarge-server admin user list --tenant <key> shows who is".into())
        }
        "tenant.delete_needs_confirmation" => Some(format!(
            "this cannot be undone. Say so: xlarge-server admin tenant delete --tenant {tenant} --yes"
        )),
        _ => None,
    }
}

/// A debug build's walks. With `XLARGE_WALK_PROVIDER` set, the single sign-on
/// provider at `https://idp.walk.example` is a fake one in this process
/// (`xlarge_platform::sso::fake`), answered without the network, and every
/// other address is the real network's. The walk's browser intercepts the
/// provider's sign-in page. With `XLARGE_WALK_WHATSAPP` set, Meta's Graph
/// endpoint answers a send in this process too, so a walk never messages a
/// real number and no token leaves this machine. Two gates, as for
/// `XLARGE_CODE_TO_LOG`: a release build has none of this, and a debug build
/// only when somebody at a terminal or a walk set the variable. With
/// `XLARGE_WALK_IYS`, the campaign registry port is the no-socket fake too.
/// With `XLARGE_WALK_SITE`, `walk.localhost` is a proved domain: no DNS can
/// carry its record.
#[cfg(debug_assertions)]
pub(crate) fn walk_provider() {
    let mut walked: Option<xlarge_platform::egress::Egress> = None;
    if std::env::var_os("XLARGE_WALK_PROVIDER").is_some() {
        let fake = xlarge_platform::sso::fake::Fake::for_the_walk(
            "idp.walk.example",
            "xl-walk",
            "walk-secret",
        );
        let host = fake.host.clone();
        let answer: xlarge_platform::egress::Deliver = std::sync::Arc::new(move |outgoing| {
            let fake = fake.clone();
            Box::pin(async move {
                fake.answer(&outgoing)
                    .ok_or_else(|| AppError::new("egress.unreachable"))
            })
        });
        walked = Some(
            walked
                .unwrap_or_else(xlarge_platform::egress::Egress::real)
                .also_answering(host, answer),
        );
        eprintln!(
            "XLARGE_WALK_PROVIDER: single sign-on at https://idp.walk.example is a fake provider in this process"
        );
    }
    if std::env::var_os("XLARGE_WALK_WHATSAPP").is_some() {
        let sent = std::sync::atomic::AtomicU64::new(0);
        let answer: xlarge_platform::egress::Deliver = std::sync::Arc::new(move |_outgoing| {
            let number = sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let body = serde_json::json!({
                "messages": [{ "id": format!("wamid.walk.{number}") }],
            })
            .to_string()
            .into_bytes();
            Box::pin(async move { Ok(xlarge_platform::egress::Answer { status: 200, body }) })
        });
        walked = Some(
            walked
                .unwrap_or_else(xlarge_platform::egress::Egress::real)
                .also_answering("graph.facebook.com".to_string(), answer),
        );
        eprintln!("XLARGE_WALK_WHATSAPP: Meta's Graph endpoint is a fake one in this process");
    }
    if std::env::var_os("XLARGE_WALK_IYS").is_some() {
        static FAKE: std::sync::LazyLock<xlarge_module_campaigns::iys::Fake> =
            std::sync::LazyLock::new(xlarge_module_campaigns::iys::Fake::new);
        let _ = xlarge_module_campaigns::iys::wire(&*FAKE);
        eprintln!("XLARGE_WALK_IYS: the registry is a fake in this process");
    }
    if std::env::var_os("XLARGE_WALK_SITE").is_some() {
        xlarge_platform::dns_txt::stand_in_for_this_process(std::sync::Arc::new(|name, _value| {
            Box::pin(async move { name == "_xlarge-site.walk.localhost" })
        }));
        eprintln!("XLARGE_WALK_SITE: the TXT record of walk.localhost is answered in this process");
    }
    if let Some(egress) = walked {
        xlarge_platform::egress::stand_in_for_this_process(egress);
    }
}
