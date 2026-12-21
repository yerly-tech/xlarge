//! `xlarge-server serve` (spec 087): the agents' settings, the workspace a server answers for, and the server itself with its doors.

use super::*;

/// What this server allows a workspace's agent (spec 033), from its settings;
/// and the company's model, if it provides one (spec 148).
#[allow(clippy::too_many_arguments)]
pub(crate) fn agent_settings(
    sealing_key_file: Option<&std::path::Path>,
    cloud_models: &str,
    local_models: &str,
    company_model: &str,
    company_model_url: Option<&str>,
    company_model_key_file: Option<&std::path::Path>,
    company_models: &str,
    company_model_level: &str,
    company_asks_hour_person: u64,
    company_asks_day_person: u64,
    company_asks_day_workspace: u64,
    company_max_tokens: u64,
    company_max_input_tokens: u64,
    company_seconds: u64,
) -> Result<xlarge_platform::agents::Settings> {
    use xlarge_platform::agents::{LocalModel, Settings, Shape};
    let sealing = sealing_key_file
        .map(xlarge_platform::second_step::Key::from_file)
        .transpose()?
        .map(std::sync::Arc::new);
    let cloud_closed = match cloud_models.trim() {
        "open" => false,
        "closed" => true,
        other => {
            return Err(AppError::new("server.cloud_models_open_or_closed").with("given", other));
        }
    };
    let mut local = Vec::new();
    for named in local_models
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        let bad = || AppError::new("server.local_model_unreadable").with("given", named);
        let (name, rest) = named.split_once('=').ok_or_else(bad)?;
        let (shape, base_url) = rest.split_once('@').ok_or_else(bad)?;
        let shape = match shape.trim() {
            "openai" => Shape::Openai,
            "anthropic" => Shape::Anthropic,
            _ => return Err(bad()),
        };
        local.push(LocalModel {
            name: name.trim().to_string(),
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            shape,
        });
    }
    // Blind is the only level the company's model is ever run at, so a server
    // set to anything else does not start, whether the model is on or off.
    if company_model_level.trim() != "blind" {
        return Err(AppError::new("server.company_model_level_blind")
            .with("given", company_model_level.trim()));
    }
    let company = company_model_of(
        company_model,
        company_model_url,
        company_model_key_file,
        company_models,
        company_asks_hour_person,
        company_asks_day_person,
        company_asks_day_workspace,
        company_max_tokens,
        company_max_input_tokens,
        company_seconds,
        // The same seam as the clock: a test passes `release: true` and proves
        // the refusal without building the release binary.
        !cfg!(debug_assertions),
    )?;
    Ok(Settings {
        sealing,
        cloud_closed,
        local,
        company,
    })
}

/// A key that is not a secret: the stand-in never sends it. `Debug` still
/// redacts it, and it is not a string a real provider would accept.
const SCRIPTED_KEY: &str = "not-a-secret";

/// The company model from the server's settings.
///
/// `off` is none. `on` is the provider named by the URL, the key file and the
/// model list. `scripted` is the in-process stand-in: off unless asked for,
/// refused when `release` is set (a build without debug assertions) and refused
/// when the URL's host is not this machine. An empty URL is this machine. A
/// localhost URL is only the gate — the stand-in is never fetched from it.
#[allow(clippy::too_many_arguments)]
fn company_model_of(
    mode: &str,
    url: Option<&str>,
    key_file: Option<&std::path::Path>,
    models: &str,
    asks_hour_person: u64,
    asks_day_person: u64,
    asks_day_workspace: u64,
    max_tokens: u64,
    max_input_tokens: u64,
    seconds: u64,
    release: bool,
) -> Result<Option<xlarge_platform::agents::CompanyModel>> {
    use xlarge_platform::agents::CompanyModel;
    match mode.trim() {
        "off" => Ok(None),
        "on" => {
            let url = url
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .ok_or_else(|| AppError::new("server.company_model_needs_url"))?;
            let path = key_file.ok_or_else(|| AppError::new("server.company_model_needs_key"))?;
            // Read once, here. It is never written to a database, a log line or
            // a `Debug` line, and the error names the file and never its text.
            let key = std::fs::read_to_string(path).map_err(|_| {
                AppError::new("server.company_model_key_unreadable").with("path", path.display())
            })?;
            let key = key.trim().to_string();
            if key.is_empty() {
                return Err(AppError::new("server.company_model_key_unreadable")
                    .with("path", path.display()));
            }
            let models = model_names(models);
            if models.is_empty() {
                return Err(AppError::new("server.company_model_needs_models"));
            }
            positive(max_tokens, max_input_tokens, seconds)?;
            Ok(Some(CompanyModel {
                url: url.trim_end_matches('/').to_string(),
                key,
                models,
                max_tokens,
                max_input_tokens,
                budget: Duration::from_secs(seconds),
                asks_hour_person: asks_hour_person as i64,
                asks_day_person: asks_day_person as i64,
                asks_day_workspace: asks_day_workspace as i64,
            }))
        }
        "scripted" => {
            if release {
                return Err(AppError::new("server.company_model_scripted_refused"));
            }
            if let Some(url) = url.map(str::trim).filter(|url| !url.is_empty())
                && !scripted_url_is_local(url)
            {
                return Err(
                    AppError::new("server.company_model_scripted_localhost").with("url", url)
                );
            }
            positive(max_tokens, max_input_tokens, seconds)?;
            Ok(Some(CompanyModel {
                url: xlarge_platform::agents::company::SCRIPTED_ADDRESS.to_string(),
                key: SCRIPTED_KEY.to_string(),
                models: vec!["scripted".to_string()],
                max_tokens,
                max_input_tokens,
                budget: Duration::from_secs(seconds),
                asks_hour_person: asks_hour_person as i64,
                asks_day_person: asks_day_person as i64,
                asks_day_workspace: asks_day_workspace as i64,
            }))
        }
        other => Err(AppError::new("server.company_model_on_or_off").with("given", other)),
    }
}

fn model_names(models: &str) -> Vec<String> {
    models
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn positive(max_tokens: u64, max_input_tokens: u64, seconds: u64) -> Result<()> {
    if max_tokens == 0 || max_input_tokens == 0 || seconds == 0 {
        return Err(AppError::new("server.company_model_needs_a_positive_limit"));
    }
    Ok(())
}

/// Whether a scripted URL's host is this machine. The host is parsed, not
/// matched by prefix, so `127.0.0.1.evil.com` is somebody else's machine.
fn scripted_url_is_local(url: &str) -> bool {
    matches!(
        host_of(url).as_deref(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    )
}

fn host_of(url: &str) -> Option<String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }
    let hostport = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if let Some(inner) = hostport.strip_prefix('[') {
        let end = inner.find(']')?;
        let host = &inner[..end];
        if host.is_empty() {
            return None;
        }
        return Some(format!("[{}]", host.to_ascii_lowercase()));
    }
    let host = hostport.split(':').next().unwrap_or("");
    if host.is_empty() {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// How long a server waits before looking for its workspace again.
pub(crate) const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(5);

/// The workspace this server answers for, waited for rather than demanded.
///
/// The documented first run starts the server and then creates the workspace
/// with a command that runs inside the same container. A server that stopped
/// because the workspace was missing could never be reached to create it, so it
/// says what to run and looks again until somebody has.
pub(crate) async fn wait_for_the_workspace<F, Fut>(
    mut look: F,
    maintenance: impl Fn() -> bool,
    pause: Duration,
) -> Result<Tenant>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Tenant>>,
{
    let mut said = false;
    loop {
        match look().await {
            Ok(record) => return Ok(record),
            // Docker kills every exec when PID 1 exits. An import creates
            // the tenant suspended and activates it only after restoring the
            // schema and files. Recheck the flag on every refusal so a
            // suspension outside maintenance still stops startup.
            Err(err)
                if err.code == "tenant.not_found"
                    || (err.code == "tenant.not_served"
                        && matches!(
                            err.params.get("state").map(String::as_str),
                            Some("suspended" | "deleted")
                        )
                        && maintenance()) =>
            {
                if !said {
                    tracing::warn!(
                        advice = hint(&err).unwrap_or_default(),
                        "waiting for the workspace"
                    );
                    said = true;
                }
                tokio::time::sleep(pause).await;
            }
            Err(err) => return Err(err),
        }
    }
}

/// The tenant the server answers for, refused unless it is registered and in a
/// state that is served.
pub(crate) async fn resolve_served_tenant(db: &Db, id: &TenantId) -> Result<Tenant> {
    tenant::migrate(db).await?;
    let record = match tenant::get(db, id.as_str()).await {
        Ok(record) => record,
        // An in-memory database is empty at every boot and thrown away at exit,
        // so a developer's tenant is registered here. A command could not do it:
        // its writes would die with its own process.
        Err(err) if err.code == "tenant.not_found" && db.is_in_memory() => {
            tracing::warn!(tenant = id.as_str(), "registering a throwaway tenant");
            // A developer's throwaway workspace is the build's first own kind
            // (the kind registry, spec 207 step 1.2): the vertical every
            // screen is tried on. A build that brings none makes it no kind.
            let first = crate::kinds::all()
                .first()
                .and_then(|own| own.preset().ok())
                .map(|preset| preset.key);
            let (record, _) = provision_as(
                db,
                NewTenant {
                    key: id.as_str().to_string(),
                    name: id.as_str().to_string(),
                    timezone: None,
                    base_currency: None,
                    state: None,
                },
                first.as_deref(),
                None,
            )
            .await?;
            seed_developer(db, &record).await?;
            grant_throwaway_enterprise(db, &record).await?;
            record
        }
        Err(err) => return Err(err),
    };
    if !record.state()?.serves_requests() {
        return Err(AppError::forbidden("tenant.not_served")
            .with("tenant", &record.key)
            .with("state", &record.state));
    }
    Ok(record)
}

/// A throwaway in-memory tenant is where the enterprise build's screens are
/// walked. The community binary adds nothing here: it has no extra modules.
/// A database that is kept is granted by the operator, one module at a time.
async fn grant_throwaway_enterprise(db: &Db, record: &Tenant) -> Result<()> {
    if !db.is_in_memory() || crate::extras::all().is_empty() {
        return Ok(());
    }
    let handle = db.tenant_as_server(&record.id()?).await?;
    for extra in crate::extras::all() {
        let module = extra.manifest()?.key;
        xlarge_platform::entitlement::grant(
            db,
            &record.key,
            &module,
            Some("throwaway enterprise module".to_string()),
            None,
        )
        .await?;
        crate::modules::enable(&handle, &module).await?;
    }
    Ok(())
}

/// The company door's port, the file with its key's digest, the console, and
/// the commit it says.
pub(crate) type CompanyDoor = (u16, PathBuf, String, Option<String>);

/// Let an idle workspace's connections go, then hand unused pages back.
///
/// The clock is `XLARGE_WORKSPACE_IDLE_SECS` (fifteen minutes when unset).
/// The sweep ticks often enough that a workspace is dropped soon after it
/// goes quiet, including when a rehearsal sets the clock to a few seconds.
/// Pages are asked for only after `forget_counts` has dropped the last
/// COUNTED handle of the databases just reaped (spec 151).
fn start_idle_workspaces(db: Db) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    tokio::spawn(async move {
        let idle = xlarge_platform::db::workspace_idle_after();
        let tick = std::time::Duration::from_secs(15)
            .min(idle / 2)
            .max(std::time::Duration::from_secs(1));
        loop {
            tokio::time::sleep(tick).await;
            let dropped = db.reap_idle(idle).await;
            for name in &dropped {
                xlarge_platform::door::forget_counts(name);
            }
            db.release_if_quiet(idle);
            if !dropped.is_empty() {
                tracing::info!(
                    dropped = dropped.len(),
                    "idle workspaces let go of their connections"
                );
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve(
    db: Db,
    store: Store,
    served: workspaces::Served,
    demo: Option<demo::Demo>,
    sign_up: Option<sign_up::SignUp>,
    legal: Option<String>,
    site_domain: Option<String>,
    port: u16,
    web: Option<PathBuf>,
    client_header: Option<xlarge_door::http::ClientHeader>,
    company: Option<CompanyDoor>,
) -> Result<()> {
    let registry = modules::registry()?;
    if let Some(demo) = &demo {
        demo.start_pool(&db, &store).await?;
    }
    start_the_jobs(
        db.clone(),
        store.clone(),
        served.clone(),
        registry.clone(),
        demo.clone(),
    )
    .await?;
    start_idle_workspaces(db.clone());
    // The vectors behind `.similar` (spec 148, part E), made again in the
    // background when the model changes or a record is new.
    start_meaning(db.clone(), served.clone());
    // The owners' own takeouts (spec 082), made one at a time on a loop of
    // their own, where the server offers them.
    if takeout::offered() {
        takeout::start(db.clone(), store.clone());
    }
    if let Some((company_port, key_digest_file, console, commit)) = company {
        let door = xlarge_door::company::router_with(
            xlarge_door::company::Company {
                db: db.clone(),
                files: store.clone(),
                served: served.clone(),
                key_digest_file: Some(key_digest_file),
                console,
                commit,
            },
            crate::company::routes(),
        );
        let listener = tokio::net::TcpListener::bind(("0.0.0.0", company_port))
            .await
            .map_err(|err| {
                tracing::error!(error = %err, port = company_port, "cannot bind the company door");
                AppError::internal("server.cannot_bind")
            })?;
        tracing::info!(port = company_port, "the company door is listening");
        // The console is told apart by the connection's own address.
        let door = door.into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, door).await {
                tracing::error!(error = %err, "the company door stopped");
            }
        });
    }
    tracing::info!(actions = registry.len(), served = ?served, "registry ready");
    if let Some(folder) = &web {
        if !folder.join("index.html").is_file() {
            tracing::error!(folder = %folder.display(), "no index.html in the web client's folder");
            return Err(AppError::new("server.no_web_client").with("folder", folder.display()));
        }
        tracing::info!(folder = %folder.display(), "serving the web client");
    }
    // The client is added inside `http::router`, before the site gate: a site
    // host is the site's, never the client's page (spec 179).
    let app = http::router(
        http::Api {
            db,
            files: store,
            registry,
            served,
            turns: workspaces::Turns::default(),
            demo,
            sign_up,
            client_header,
            legal,
            site_domain,
        },
        web.as_deref(),
    );
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|err| {
            tracing::error!(error = %err, port, "cannot bind");
            xlarge_platform::error::AppError::internal("server.cannot_bind")
        })?;
    tracing::info!(port, "listening");
    // With the connection's own address on every request, which is who the
    // door counts when no proxy says otherwise (`http::client_of`).
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    axum::serve(listener, app).await.map_err(|err| {
        tracing::error!(error = %err, "server stopped");
        xlarge_platform::error::AppError::internal("server.stopped")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The company model's settings are checked before anything serves
    /// (spec 148): on needs a URL, a readable key and blind; off needs nothing.
    #[test]
    fn the_company_model_s_settings_stop_a_server_that_cannot_honour_them() {
        let dir = std::env::temp_dir().join(format!("xlarge-company-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let key = dir.join("company_model_key");
        std::fs::write(&key, "sk-company-test\n").expect("written");

        let settings =
            |on: &str, url: Option<&str>, key_file: Option<&std::path::Path>, level: &str| {
                agent_settings(
                    None,
                    "open",
                    "",
                    on,
                    url,
                    key_file,
                    "beam-free,deepseek-v4.1-flash",
                    level,
                    30,
                    200,
                    2000,
                    4000,
                    32000,
                    60,
                )
            };

        assert!(
            settings("off", None, None, "blind")
                .expect("off")
                .company
                .is_none()
        );
        // Even off, a level other than blind is a mistake.
        let level = settings("off", None, None, "full").expect_err("not blind");
        assert_eq!(level.code, "server.company_model_level_blind");
        let needed = settings("on", None, Some(&key), "blind").expect_err("no URL");
        assert_eq!(needed.code, "server.company_model_needs_url");
        let needed =
            settings("on", Some("https://company.example/v1"), None, "blind").expect_err("no key");
        assert_eq!(needed.code, "server.company_model_needs_key");
        let blind = settings("on", Some("https://company.example/v1"), Some(&key), "full")
            .expect_err("not blind");
        assert_eq!(blind.code, "server.company_model_level_blind");
        let empty = dir.join("empty");
        std::fs::write(&empty, "\n").expect("written");
        let unreadable = settings(
            "on",
            Some("https://company.example/v1"),
            Some(&empty),
            "blind",
        )
        .expect_err("an empty key");
        assert_eq!(unreadable.code, "server.company_model_key_unreadable");

        let company = settings(
            "on",
            Some("https://company.example/v1/"),
            Some(&key),
            "blind",
        )
        .expect("the company's")
        .company
        .expect("a model");
        assert_eq!(company.url, "https://company.example/v1");
        assert_eq!(company.key, "sk-company-test");
        assert_eq!(company.models, ["beam-free", "deepseek-v4.1-flash"]);
        assert_eq!(
            (company.max_tokens, company.budget),
            (4000, Duration::from_secs(60))
        );
        assert!(!format!("{company:?}").contains("sk-company-test"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The idle sweep asks the allocator only after `forget_counts` has
    /// dropped the last COUNTED handle of the databases it just reaped
    /// (spec 151). Asking inside `reap_idle` held those handles.
    #[test]
    fn the_many_tenants_memory_rehearsal_records_idle_memory_at_after_idle() {
        let script = include_str!("../../../../scripts/rehearse/many-tenants-memory.sh");
        for needle in [
            "/debug/memory",
            "allocator_held",
            "\"pooled\"",
            "\"counted\"",
            "XLARGE_DEBUG_MEMORY",
        ] {
            assert!(
                script.contains(needle),
                "the after-idle sample is missing {needle}"
            );
        }
    }

    /// Colima bind-mounts the home folder. A secret under mktemp's
    /// `/var/folders` is a bind source the VM does not have (spec 151).
    /// The throwaway folder is the repo's `target/rehearse`, and a folder
    /// outside every mounted path is refused before compose runs.
    #[test]
    fn the_rehearsal_container_files_live_under_a_mounted_path() {
        let script = include_str!("../../../../scripts/rehearse/many-tenants-memory.sh");
        assert!(
            script.contains("target/rehearse"),
            "the throwaway folder left mktemp's directory"
        );
        assert!(
            script.contains("outside a mounted path"),
            "a work folder outside a mount must fail with a clear line"
        );
        assert!(
            script.contains("\"$COMPOSE_WORK/db_password\""),
            "the secret file must be written in the mounted folder"
        );
        assert!(
            !script.contains("\"$WORK/db_password\""),
            "the secret file must not be written in the macOS temporary directory"
        );
    }

    #[test]
    fn the_idle_sweep_asks_for_pages_only_after_forgetting_door_counts() {
        let src = include_str!("serve.rs");
        let start = src
            .find("fn start_idle_workspaces")
            .expect("the idle sweep");
        let body = &src[start..];
        let reap = body.find("reap_idle").expect("reap_idle");
        let forget = body.find("forget_counts").expect("forget_counts");
        let release = body.find("release_if_quiet").expect("release_if_quiet");
        assert!(reap < forget, "the pool is dropped first");
        assert!(
            forget < release,
            "pages are asked while COUNTED handles still own the client"
        );
    }

    /// `scripted` is a development stand-in on this machine (spec 148, test 5).
    /// `release` is the build without debug assertions, passed in so this test
    /// does not need that binary.
    #[test]
    fn the_scripted_company_model_stays_on_this_machine_and_out_of_a_release() {
        let limits = |mode: &str, url: Option<&str>, release: bool| {
            company_model_of(mode, url, None, "", 30, 200, 2000, 4000, 32000, 60, release)
        };

        let release = limits("scripted", None, true).expect_err("a release build");
        assert_eq!(release.code, "server.company_model_scripted_refused");
        let outside =
            limits("scripted", Some("https://opencode.ai/v1"), false).expect_err("outside");
        assert_eq!(outside.code, "server.company_model_scripted_localhost");
        let lookalike =
            limits("scripted", Some("http://127.0.0.1.evil.com/v1"), false).expect_err("lookalike");
        assert_eq!(lookalike.code, "server.company_model_scripted_localhost");
        let userinfo =
            limits("scripted", Some("http://127.0.0.1@evil.com/v1"), false).expect_err("userinfo");
        assert_eq!(userinfo.code, "server.company_model_scripted_localhost");

        let company = limits("scripted", None, false)
            .expect("a development build")
            .expect("a model");
        assert_eq!(
            company.url,
            xlarge_platform::agents::company::SCRIPTED_ADDRESS
        );
        assert!(!format!("{company:?}").contains(SCRIPTED_KEY));

        for url in [
            "http://127.0.0.1:9/v1",
            "http://localhost/v1",
            "http://[::1]:9/v1",
        ] {
            let local = limits("scripted", Some(url), false)
                .expect(url)
                .expect("a model");
            // The given address is the gate, not where the stand-in is fetched.
            assert_eq!(
                local.url,
                xlarge_platform::agents::company::SCRIPTED_ADDRESS
            );
            assert_ne!(local.url, url.trim_end_matches('/'));
        }

        let zero = company_model_of(
            "scripted", None, None, "", 30, 200, 2000, 0, 32000, 60, false,
        )
        .expect_err("a zero ceiling");
        assert_eq!(zero.code, "server.company_model_needs_a_positive_limit");
    }
}
