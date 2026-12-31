//! A second product through the door (spec 012): what an attach records, who
//! reads a file and whether the list of files is open are the product's to
//! answer, and so is the largest upload. The product here is a shop, the way
//! Yerly's is: its files are pictures, a picture is public when the item it
//! shows is shown, and only a manager reads one otherwise.
//!
//! A binary of its own, because a process serves one product.

use axum::body::Body;
use axum::http::Request;
use tower::ServiceExt;
use xlarge_door::{Arrived, BoxFuture, NavItem, Product, Recorded};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, Attachment, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::registry::{ActionDef, ActionKind, Registry};
use xlarge_platform::tenant::{self, NewTenant};

/// The smallest real picture there is: one transparent pixel.
const ONE_PIXEL_PNG: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];
const PNG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
const LARGEST: usize = 2 * 1024 * 1024;

struct Shop;

/// The shop's own actions. Its opening hours are open to anybody (spec 032),
/// and say who asked, so a test can see that a stranger is a stranger.
fn shop_actions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "shop.hours",
            permission: "shop.public",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "When the shop is open",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    Ok(serde_json::json!({
                        "open": "08:00-20:00",
                        "askedBy": ctx.principal().user,
                    }))
                })
            },
        },
        // A guest at the counter adds to their tab (spec 032): the tab is the
        // one the platform hands over as `record`, never one the request names.
        ActionDef {
            name: "shop.tab_add",
            permission: "shop.guest",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to the tab this guest is at",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let record = input["record"].as_str().unwrap_or_default().to_string();
                    let what = input["what"].as_str().unwrap_or_default().to_string();
                    if what == "cut-before" {
                        BEFORE.pause().await;
                    }
                    let mut written = ctx
                        .handle()
                        .guarded(
                            "IF type::record($record).open != true {
                                 THROW '{\"code\":\"shop.tab_closed\"}'
                             };
                             CREATE tab_line SET tab = type::record($record), what = $what, by = $by
                                 RETURN record::id(id) AS id, type::string(tab) AS tab, what, by",
                        )
                        .bind("record", &record)
                        .bind("what", &what)
                        .bind("by", ctx.actor())
                        .run()
                        .await?;
                    if what == "panic-after" {
                        use std::sync::atomic::{AtomicBool, Ordering};
                        static FIRST: AtomicBool = AtomicBool::new(true);
                        assert!(!FIRST.swap(false, Ordering::Relaxed), "panic after insert");
                    }
                    if what == "cut-after" {
                        AFTER.pause().await;
                    }
                    let line: Vec<serde_json::Value> = written.take(1)?;
                    Ok(line.into_iter().next().unwrap_or_default())
                })
            },
        },
        ActionDef {
            name: "shop.tab_mine",
            permission: "shop.guest",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tab this guest is at",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    lines_of(&ctx, input["record"].as_str().unwrap_or_default()).await
                })
            },
        },
        ActionDef {
            name: "shop.tab",
            permission: "shop.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Any tab, for the people behind the counter",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id = input["id"].as_str().unwrap_or_default();
                    let record = format!("tab:{id}");
                    // The shop's own rule, which no role says: a tab whose
                    // counter is closed is read by nobody behind it.
                    let mut found = ctx
                        .handle()
                        .conn()
                        .query("SELECT VALUE counter FROM type::record($record)")
                        .bind(("record", record.clone()))
                        .await
                        .map_err(AppError::from)?;
                    let counter: Vec<Option<bool>> = found.take(0).map_err(AppError::from)?;
                    if counter.first() == Some(&Some(false)) {
                        return Err(AppError::forbidden("shop.counter_closed"));
                    }
                    lines_of(&ctx, &record).await
                })
            },
        },
        ActionDef {
            name: "shop.counter_close",
            permission: "shop.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close a tab's counter: nobody behind it reads the tab any more",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if input["hold"] == true {
                        let _running = RUNNING.try_acquire().expect("room for all five waves");
                        STARTED.add_permits(1);
                        RELEASE.acquire().await.expect("release").forget();
                        return Ok(serde_json::json!({}));
                    }
                    let id = input["id"].as_str().unwrap_or_default();
                    let record = format!("tab:{id}");
                    ctx.handle()
                        .guarded("UPDATE type::record($record) SET counter = false")
                        .bind("record", &record)
                        .run()
                        .await?;
                    Ok(serde_json::json!({ "closed": record }))
                })
            },
        },
        ActionDef {
            name: "shop.tab_close",
            permission: "shop.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close a tab, and end every guest pass for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id = input["id"].as_str().unwrap_or_default();
                    let record = format!("tab:{id}");
                    ctx.handle()
                        .guarded("UPDATE type::record($record) SET open = false")
                        .bind("record", &record)
                        .run()
                        .await?;
                    let ended = identity::end_guest_passes(ctx.handle(), &record).await?;
                    Ok(serde_json::json!({ "ended": ended }))
                })
            },
        },
    ]
}

/// A guest scanned a tab's code at the counter: the shop checks the code, the
/// way Yerly checks a table's, and asks the platform for a pass to that tab
/// alone (spec 032). A wrong code is counted against the caller's address.
async fn join(
    db: &Db,
    tenant: &str,
    input: serde_json::Value,
    client: &str,
) -> Result<serde_json::Value> {
    let handle = xlarge_platform::context::door(db, tenant).await?;
    let now = chrono::Utc::now();
    if xlarge_platform::door::is_shut(&handle, client, now).await? {
        return Err(AppError::too_many("auth.too_many_attempts").with("minutes", 15));
    }
    let tab = input["tab"].as_str().unwrap_or_default().to_string();
    let code = input["code"].as_str().unwrap_or_default();
    let mut found = handle
        .conn()
        .query("SELECT VALUE code FROM type::record('tab', $tab) WHERE open = true")
        .bind(("tab", tab.clone()))
        .await
        .map_err(AppError::from)?;
    let codes: Vec<String> = found.take(0).map_err(AppError::from)?;
    if codes.first().map(String::as_str) != Some(code) {
        xlarge_platform::door::turned_away(&handle, client, now).await?;
        return Err(AppError::new("shop.wrong_code"));
    }
    let pass =
        identity::open_guest_pass(&handle, &format!("tab:{tab}"), chrono::Duration::hours(4))
            .await?;
    Ok(serde_json::to_value(pass).expect("a pass"))
}

/// A tab's lines, oldest first.
async fn lines_of(ctx: &Ctx, record: &str) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT record::id(id) AS id, what, by, at FROM tab_line WHERE tab = type::record($record) ORDER BY at")
        .bind(("record", record.to_string()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "tab": record, "lines": lines }))
}

/// How many calls one guest's pass may make in a quarter of an hour: few, so
/// that a test reaches the limit.
const GUEST_CALLS: u32 = 8;

/// How many calls a stranger may make in a quarter of an hour: few, so that a
/// test reaches the limit.
const STRANGER_CALLS: u32 = 5;

/// The shop's own front screen (spec 029): what it is, and its ways in. One
/// button leads to a screen the shop does not serve, and is not drawn.
const FRONT: &str = r#"
surface = "shop.front"
title = "shop.title.front"

[[components]]
id = "root"
type = "Card"
title = "shop.title.front"

[[components]]
id = "what"
type = "Text"
parent = "root"
code = "shop.text.what"

[[components]]
id = "in"
type = "Button"
parent = "root"
label = "shop.action.sign_in"
action = "screen:auth.sign-in"

[[components]]
id = "nowhere"
type = "Button"
parent = "root"
label = "shop.action.nowhere"
action = "screen:shop.nowhere"
"#;

/// One tab, as the people behind the counter see it: read again whenever a
/// guest adds to it (spec 032).
const TAB: &str = r#"
surface = "shop.tab-card"
title = "shop.title.tab"
about = "id"
follows = true

[query]
action = "shop.tab"
key = "tab"

[[components]]
id = "root"
type = "Card"
title = "shop.title.tab"
"#;

/// A picker of one tab's lines, filled by the screen's read about the tab
/// (Yerly's ask of 2026-10-12): typing into its box asks about the same tab.
const PICK_A_LINE: &str = r#"
surface = "shop.pick-a-line"
title = "shop.title.tab"
about = "id"

[[reads]]
action = "shop.tab"
key = "shop.tab"
about = "id"

[[components]]
id = "root"
type = "Form"
submit = "shop.tab_close"

[[components]]
id = "line"
type = "Field"
parent = "root"
field = "line"
label = "shop.title.tab"
input = "record"
from = "shop.tab"
show = "what"
value = "what"
"#;

thread_local! {
    // Each restore reconciliation asks for the build's definitions before
    // walking every table. Count on the current-thread test runtime.
    static SCHEMA_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Product for Shop {
    fn schema_texts(&self) -> Vec<&'static str> {
        SCHEMA_SCANS.set(SCHEMA_SCANS.get() + 1);
        Vec::new()
    }

    fn registry(&self) -> Result<Registry> {
        let mut registry = Registry::new();
        registry.add(xlarge_platform::actions::definitions())?;
        registry.add(shop_actions())?;
        Ok(registry)
    }
    /// Its one module, whose tabs may be followed (spec 032): by the people
    /// behind the counter through `shop.tab`, by a guest through their own.
    fn manifests(&self) -> Result<Vec<ModuleManifest>> {
        Ok(vec![ModuleManifest::parse(
            r#"
key = "shop"
name = "The shop"
group = "shop"
edition = "community"
schema_version = 1

[[follows]]
table = "tab"
reads = ["shop.tab", "shop.tab_mine"]
changed_by = [{ table = "tab_line", link = "tab" }]
"#,
        )?])
    }
    fn surfaces(&self) -> Vec<(&'static str, &'static str)> {
        vec![]
    }
    /// The platform's own screens, the two doors among them; and, as Yerly
    /// does, the code screen under the password door's name too, because the
    /// client asks for `auth.sign-in` when nobody is signed in.
    fn surface(&self, name: &str) -> Result<&'static str> {
        match name {
            "shop.front" => return Ok(FRONT),
            "shop.tab-card" => return Ok(TAB),
            "shop.pick-a-line" => return Ok(PICK_A_LINE),
            // A shop's people have no passwords, so no screen to choose one.
            "auth.password" => {
                return Err(AppError::not_found("surface.unknown").with("surface", name));
            }
            _ => {}
        }
        let name = if name == "auth.sign-in" {
            "auth.sign-in-with-code"
        } else {
            name
        };
        xlarge_platform::SURFACES
            .iter()
            .find(|(screen, _)| *screen == name)
            .map(|(_, text)| *text)
            .ok_or_else(|| AppError::not_found("surface.unknown").with("surface", name))
    }
    fn dictionary(&self, _language: &str) -> Result<serde_json::Value> {
        Ok(serde_json::json!({ "shell.product": "The corner shop", "shell.product_mark": "CS" }))
    }
    fn platform_nav(&self) -> &'static [NavItem] {
        &[]
    }
    fn groups(&self) -> &'static [(&'static str, &'static str)] {
        &[("shop", "blue")]
    }
    fn front_screen(&self) -> Option<&'static str> {
        Some("shop.front")
    }
    /// A showcase of the shop's own, which no screen of the catalog draws.
    fn front_page(&self) -> Option<&'static str> {
        Some("/tanitim/")
    }
    /// A shop's people come in with a code, never a password.
    fn is_door_action(&self, name: &str) -> bool {
        matches!(
            name,
            "auth.sign_in_with_code" | "auth.request_code" | "shop.join"
        )
    }
    /// And then with a code from their authenticator app (spec 031), as the
    /// company console's people do.
    fn second_step(&self) -> Option<&xlarge_platform::second_step::Key> {
        static KEY: std::sync::OnceLock<xlarge_platform::second_step::Key> =
            std::sync::OnceLock::new();
        Some(KEY.get_or_init(xlarge_platform::second_step::Key::generate))
    }
    /// Its first step is its own; what that step opens is the platform's.
    fn door_action<'a>(
        &'a self,
        db: &'a Db,
        tenant: &'a str,
        name: &'a str,
        input: serde_json::Value,
        _token: Option<&'a str>,
        client: &'a str,
    ) -> BoxFuture<'a, Result<serde_json::Value>> {
        Box::pin(async move {
            if name == "shop.join" {
                return join(db, tenant, input, client).await;
            }
            if name != "auth.sign_in_with_code" {
                return Err(AppError::not_found("action.unknown").with("action", name));
            }
            let handle = xlarge_platform::context::door(db, tenant).await?;
            let email = input["email"].as_str().unwrap_or_default();
            let code = input["code"].as_str().unwrap_or_default();
            let (held, _) = identity::sign_in_for_a_second_step(
                &handle,
                email,
                identity::Credential::Code(code),
            )
            .await;
            Ok(serde_json::to_value(held?).expect("an answer"))
        })
    }

    /// A picture by its first bytes, whatever it claims; about nothing until
    /// the shop's own action says which item it shows.
    fn attach_rule<'a>(
        &'a self,
        _ctx: &'a Ctx,
        arrived: Arrived<'a>,
    ) -> BoxFuture<'a, Result<Recorded>> {
        Box::pin(async move {
            if !arrived.head.starts_with(&PNG) {
                return Err(AppError::new("shop.not_a_picture"));
            }
            Ok(Recorded {
                content_type: "image/png".into(),
                about: None,
            })
        })
    }

    /// Public while the item it shows is shown, read from the item itself.
    fn public_file<'a>(
        &'a self,
        handle: &'a Handle,
        attachment: &'a Attachment,
    ) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let Some((table, id)) = attachment.about.as_deref().and_then(|a| a.split_once(':'))
            else {
                return Ok(false);
            };
            let mut answer = handle
                .conn()
                .query("RETURN type::record($table, $id).shown")
                .bind(("table", table.to_string()))
                .bind(("id", id.to_string()))
                .await
                .map_err(AppError::from)?;
            let shown: Option<bool> = answer.take(0).map_err(AppError::from)?;
            Ok(shown == Some(true))
        })
    }

    fn may_read<'a>(
        &'a self,
        ctx: &'a Ctx,
        _attachment: &'a Attachment,
    ) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move { Ok(matches!(ctx.principal().role, Role::Owner | Role::Manager)) })
    }

    fn files_listed(&self, _ctx: &Ctx) -> bool {
        false
    }

    fn largest_upload(&self) -> usize {
        LARGEST
    }

    fn stranger_calls(&self) -> u32 {
        STRANGER_CALLS
    }

    fn guest_calls(&self) -> u32 {
        GUEST_CALLS
    }

    /// The shop keeps a traffic record (Yerly's spec 029): here, every act
    /// it is told of, and whether a door action's answer opened a session.
    fn traffic<'a>(
        &'a self,
        _db: &'a Db,
        act: xlarge_door::Traffic,
        answer: Option<&'a serde_json::Value>,
    ) -> BoxFuture<'a, ()> {
        let answered = answer.is_some();
        Box::pin(async move {
            TRAFFIC.lock().expect("the record").push((act, answered));
        })
    }
}

/// Every act the shop was told of, in this process.
static TRAFFIC: std::sync::Mutex<Vec<(xlarge_door::Traffic, bool)>> =
    std::sync::Mutex::new(Vec::new());

struct Fixture {
    router: axum::Router,
    db: Db,
    handle: Handle,
    store: Store,
    tenant: TenantId,
    /// Each person's authenticator app, as the secret it scanned and the last
    /// step a code of it was typed for.
    apps: std::sync::Mutex<std::collections::HashMap<String, (Vec<u8>, i64)>>,
}

async fn a_shop() -> Fixture {
    let db = Db::in_memory().await.expect("a database");
    a_shop_on(db, xlarge_door::Limits::testing()).await
}

/// The shop on a database of the caller's choosing: a real server in the
/// rehearsal below.
async fn a_shop_on(db: Db, limits: xlarge_door::Limits) -> Fixture {
    xlarge_door::install(Shop);
    let store = Store::in_memory();
    tenant::create(
        &db,
        NewTenant {
            key: "corner".into(),
            name: "The corner shop".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("a workspace");
    xlarge_platform::entitlement::grant(&db, "corner", "shop", None, None)
        .await
        .expect("the shop's own module");
    let tenant = TenantId::parse("corner").expect("a key");
    let handle = db.tenant(&tenant).await.expect("a handle");
    identity::migrate(&handle).await.expect("its people");
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("staff@example.com", Role::Staff),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("a person");
    }
    handle
        .conn()
        .query(
            "DEFINE TABLE item SCHEMALESS; CREATE item:shown SET shown = true; CREATE item:hidden SET shown = false;
             DEFINE TABLE tab SCHEMALESS; CREATE tab:t4 SET code = '4444', open = true; CREATE tab:t5 SET code = '5555', open = true;
             DEFINE TABLE tab_line SCHEMALESS; DEFINE FIELD at ON tab_line TYPE datetime DEFAULT time::now();",
        )
        .await
        .expect("items")
        .check()
        .expect("items");
    let router = xlarge_door::http::router(xlarge_door::http::Api {
        db: db.clone(),
        files: store.clone(),
        registry: Shop.registry().expect("a registry"),
        served: xlarge_door::workspaces::Served::One(tenant.clone()),
        turns: xlarge_door::workspaces::Turns::default(),
        limits,
        client_header: None,
    });
    Fixture {
        router,
        db,
        handle,
        store,
        tenant,
        apps: Default::default(),
    }
}

/// What an app reads out of an `otpauth://` link: the secret's bytes.
fn secret_of(link: &str) -> Vec<u8> {
    let encoded = link
        .split("secret=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .expect("a secret in the link");
    let mut bits: u64 = 0;
    let mut count = 0;
    let mut out = Vec::new();
    for c in encoded.chars() {
        bits = (bits << 5) | "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".find(c).expect("base32") as u64;
        count += 5;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

impl Fixture {
    /// A session through both steps, as the shop's people sign in (spec
    /// 031): their app set up at the first, its code at every later one, a
    /// step on from the last, since a code is taken once. One step opens
    /// nothing here (spec 035).
    async fn token(&self, email: &str) -> String {
        use xlarge_platform::second_step;
        let key = xlarge_door::product()
            .second_step()
            .expect("the shop's key");
        let held = identity::sign_in_for_a_second_step(
            &self.handle,
            email,
            identity::Credential::Password("a long enough password"),
        )
        .await
        .0
        .expect("the first step");
        let known = self.apps.lock().expect("apps").get(email).cloned();
        let (secret, step) = match known {
            Some((secret, last)) => (secret, last + 1),
            None => {
                let setup = second_step::setup(&self.handle, key, &held.token, "The corner shop")
                    .await
                    .expect("an app set up");
                (
                    secret_of(&setup.link),
                    second_step::step_of(chrono::Utc::now()),
                )
            }
        };
        let at =
            chrono::DateTime::from_timestamp(step * second_step::STEP_SECONDS, 0).expect("a time");
        let typed = format!("{:06}", second_step::code_at(&secret, step));
        let grant = second_step::finish(&self.handle, key, &held.token, &typed, at)
            .await
            .expect("signed in");
        self.apps
            .lock()
            .expect("apps")
            .insert(email.to_string(), (secret, step));
        grant.token
    }

    async fn send(&self, request: Request<Body>) -> (u16, Vec<u8>) {
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("an answer");
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        (status, body.to_vec())
    }

    async fn json(&self, request: Request<Body>) -> (u16, serde_json::Value) {
        let (status, body) = self.send(request).await;
        (
            status,
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
        )
    }

    async fn upload(
        &self,
        token: &str,
        claimed: &str,
        about: &str,
        bytes: Vec<u8>,
    ) -> (u16, serde_json::Value) {
        self.json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", claimed)
                .header("x-file-name", "front.png")
                .header("x-file-about", about)
                .body(Body::from(bytes))
                .expect("a request"),
        )
        .await
    }

    async fn action(
        &self,
        token: &str,
        action: &str,
        context: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        self.json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/action")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context })
                        .to_string(),
                ))
                .expect("a request"),
        )
        .await
    }

    /// A record followed through a read, with a session in the header or a
    /// ticket in the address.
    async fn follow(
        &self,
        token: Option<&str>,
        ticket: Option<&str>,
        record: &str,
        read: &str,
    ) -> axum::response::Response {
        let mut uri = format!("/api/v1/follow?record={record}&read={read}");
        if let Some(ticket) = ticket {
            uri.push_str(&format!("&ticket={ticket}"));
        }
        let mut request = Request::builder().uri(uri);
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        self.router
            .clone()
            .oneshot(request.body(Body::empty()).expect("a request"))
            .await
            .expect("an answer")
    }

    /// A record followed with what the screen saw of it (spec 140).
    async fn follow_seen(
        &self,
        token: &str,
        record: &str,
        read: &str,
        seen: &str,
    ) -> axum::response::Response {
        let uri = format!("/api/v1/follow?record={record}&read={read}&seen={seen}");
        self.router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("an answer")
    }

    /// An action sent with a retry key (spec 032).
    async fn action_once(
        &self,
        token: &str,
        key: &str,
        action: &str,
        context: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        self.json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/action")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", key)
                .body(Body::from(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context })
                        .to_string(),
                ))
                .expect("a request"),
        )
        .await
    }

    async fn lines_at(&self, tab: &str) -> Vec<serde_json::Value> {
        let owner = self.token("owner@example.com").await;
        let (_, read) = self
            .action(&owner, "shop.tab", serde_json::json!({ "id": tab }))
            .await;
        read["lines"].as_array().cloned().unwrap_or_default()
    }

    /// A guest's pass to one tab, by its code.
    async fn join(&self, tab: &str, code: &str) -> (u16, serde_json::Value) {
        self.stranger("shop.join", serde_json::json!({ "tab": tab, "code": code }))
            .await
    }

    async fn pass(&self, tab: &str, code: &str) -> String {
        let (status, pass) = self.join(tab, code).await;
        assert_eq!(status, 200, "{pass}");
        pass["token"].as_str().expect("a token").to_string()
    }

    /// An action asked with no session at all.
    async fn stranger(&self, action: &str, context: serde_json::Value) -> (u16, serde_json::Value) {
        self.json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/action")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context })
                        .to_string(),
                ))
                .expect("a request"),
        )
        .await
    }

    async fn download(&self, id: &str, token: Option<&str>) -> (u16, Vec<u8>) {
        let mut request = Request::builder().uri(format!("/api/v1/files/{id}"));
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        self.send(request.body(Body::empty()).expect("a request"))
            .await
    }

    async fn files_kept(&self) -> usize {
        self.store
            .keys(&files::prefix_of(&self.tenant))
            .await
            .expect("keys")
            .len()
    }
}

#[tokio::test]
async fn what_an_attach_records_is_the_product_s_answer() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;

    // A picture claiming to be a page is recorded as the picture it is, and
    // about nothing: the shop's own action says which item it shows.
    let (status, picture) = shop
        .upload(&owner, "text/html", "item:shown", ONE_PIXEL_PNG.to_vec())
        .await;
    assert_eq!(status, 200, "{picture}");
    assert_eq!(picture["contentType"], "image/png");
    assert!(picture["about"].is_null(), "{picture}");

    // A page claiming to be a picture is refused in the shop's words, and not
    // a byte of it is kept.
    let (status, refused) = shop
        .upload(
            &owner,
            "image/png",
            "item:shown",
            b"<html><script>steal()</script>".to_vec(),
        )
        .await;
    assert!((400..500).contains(&status), "{refused}");
    assert_eq!(refused["code"], "shop.not_a_picture");
    assert_eq!(shop.files_kept().await, 1);

    // And the action called by hand cannot record the picture's bytes as a
    // page, nor say what it is about when the shop would not.
    for (claimed, about) in [("text/html", None), ("image/png", Some("item:hidden"))] {
        let (status, refused) = shop
            .action(
                &owner,
                "files.attach",
                serde_json::json!({ "key": picture["key"], "name": "front.html",
                                    "contentType": claimed, "about": about }),
            )
            .await;
        assert!((400..500).contains(&status), "{refused}");
        assert_eq!(refused["code"], "files.recorded_otherwise", "{refused}");
    }
    assert_eq!(shop.files_kept().await, 1);
}

#[tokio::test]
async fn a_file_is_read_by_a_stranger_or_a_person_only_as_the_product_answers() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let staff = shop.token("staff@example.com").await;
    let mut ids = vec![];
    for item in ["item:shown", "item:hidden"] {
        let (status, picture) = shop
            .upload(&owner, "image/png", "", ONE_PIXEL_PNG.to_vec())
            .await;
        assert_eq!(status, 200, "{picture}");
        let id = picture["id"].as_str().expect("an id").to_string();
        files::set_about(&shop.handle, &id, Some(item))
            .await
            .expect("about the item");
        ids.push(id);
    }
    let (shown, hidden) = (&ids[0], &ids[1]);

    // Somebody with no session reads the picture of an item that is shown,
    // and not the picture of one that is not.
    let (status, bytes) = shop.download(shown, None).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, ONE_PIXEL_PNG);
    let (status, _) = shop.download(hidden, None).await;
    assert_eq!(status, 401);

    // Signed in, a manager reads either; the staff read neither, by the link
    // or by the action.
    assert_eq!(shop.download(hidden, Some(&owner)).await.0, 200);
    let (status, refused) = shop.download(hidden, Some(&staff)).await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&refused).expect("json")["code"],
        "files.may_not_read"
    );
    let (status, refused) = shop
        .action(&staff, "files.get", serde_json::json!({ "id": shown }))
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "files.may_not_read");

    // And the list of files is closed, to the owner as well.
    let (status, refused) = shop
        .action(&owner, "files.list", serde_json::json!({}))
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "files.list_closed");
}

/// A picture read by somebody outside the workspace is given under its id,
/// never under the name the uploader's device gave it, and what it said of
/// where it was taken was never kept (Yerly's P3 audit, 2026-10-08).
#[tokio::test]
async fn a_stranger_gets_a_picture_under_its_id_and_without_where_it_was_taken() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let placed = a_pixel_with_a_place();
    let (status, picture) = shop
        .json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {owner}"))
                .header("content-type", "image/png")
                .header("x-file-name", "IMG_2034%20Ayse%20at%20home.PNG")
                .body(Body::from(placed))
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{picture}");
    let id = picture["id"].as_str().expect("an id").to_string();
    files::set_about(&shop.handle, &id, Some("item:shown"))
        .await
        .expect("about the item");

    let name_and_bytes = |token: Option<String>| {
        let router = shop.router.clone();
        let id = id.clone();
        async move {
            let mut request = Request::builder().uri(format!("/api/v1/files/{id}"));
            if let Some(token) = token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            let response = router
                .oneshot(request.body(Body::empty()).expect("a request"))
                .await
                .expect("an answer");
            assert_eq!(response.status().as_u16(), 200);
            let name = response
                .headers()
                .get("content-disposition")
                .and_then(|value| value.to_str().ok())
                .expect("a name")
                .to_string();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("a body");
            (name, bytes.to_vec())
        }
    };
    let (name, bytes) = name_and_bytes(None).await;
    assert!(name.contains(&format!("\"{id}.png\"")), "{name}");
    assert!(!name.contains("Ayse") && !name.contains("IMG"), "{name}");
    assert_eq!(bytes, ONE_PIXEL_PNG, "the place was never kept");
    let (name, _) = name_and_bytes(Some(owner)).await;
    assert!(name.contains("IMG_2034 Ayse at home.PNG"), "{name}");
}

/// The one pixel, with a place written into it as a camera app writes one.
fn a_pixel_with_a_place() -> Vec<u8> {
    let mut placed = ONE_PIXEL_PNG[..33].to_vec();
    let text = b"Location\0Ayse's street, 41";
    placed.extend_from_slice(&u32::try_from(text.len()).expect("short").to_be_bytes());
    placed.extend_from_slice(b"tEXt");
    placed.extend_from_slice(text);
    placed.extend_from_slice(&[0, 0, 0, 0]);
    placed.extend_from_slice(&ONE_PIXEL_PNG[33..]);
    placed
}

/// A picture kept before its place was removed on the way in (30255fa) still
/// holds it. Somebody outside the workspace is given it without, and the
/// workspace's own people the file as it was kept, which is not written again
/// (Yerly, 2026-10-08: plus's public photos went up with their EXIF).
#[tokio::test]
async fn a_picture_kept_with_its_place_is_given_out_without_it() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let (status, picture) = shop
        .upload(&owner, "image/png", "", ONE_PIXEL_PNG.to_vec())
        .await;
    assert_eq!(status, 200, "{picture}");
    let id = picture["id"].as_str().expect("an id").to_string();
    files::set_about(&shop.handle, &id, Some("item:shown"))
        .await
        .expect("about the item");
    let row = files::get(&shop.handle, &id).await.expect("its row");
    let kept_as = |bytes: Vec<u8>| {
        let (store, handle, key, id) = (
            shop.store.clone(),
            shop.handle.clone(),
            row.key.clone(),
            id.clone(),
        );
        async move {
            let checksum = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
            let size = bytes.len() as i64;
            store.put(&key, bytes).await.expect("kept");
            handle
                .conn()
                .query(
                    "UPDATE type::record('attachment', $id) SET size = $size, checksum = $checksum",
                )
                .bind(("id", id))
                .bind(("size", size))
                .bind(("checksum", checksum))
                .await
                .expect("its row")
                .check()
                .expect("its row");
        }
    };

    // Kept as a file was kept before: the bytes as they came, place and all.
    let placed = a_pixel_with_a_place();
    kept_as(placed.clone()).await;
    let (status, bytes) = shop.download(&id, None).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, ONE_PIXEL_PNG, "the place is not given out");
    let (status, bytes) = shop.download(&id, Some(&owner)).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, placed, "the workspace's own read what is kept");
    assert_eq!(
        shop.store.get(&row.key).await.expect("kept"),
        placed,
        "nothing is written on the way out"
    );

    // A picture whose structure cannot be followed is not given out at all,
    // since what it holds cannot be told; its own people still read it.
    let cut = placed[..placed.len() - 20].to_vec();
    kept_as(cut.clone()).await;
    assert_eq!(shop.download(&id, None).await.0, 404);
    assert_eq!(shop.download(&id, Some(&owner)).await, (200, cut));
}

#[tokio::test]
async fn an_upload_above_the_product_s_largest_is_refused_in_its_words() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let mut too_much = PNG.to_vec();
    too_much.resize(LARGEST + 1, 0);
    let (status, refused) = shop.upload(&owner, "image/png", "", too_much).await;
    assert_eq!(status, 413, "{refused}");
    assert_eq!(refused["code"], "files.too_large");
    assert_eq!(refused["params"]["most"], "2");
    assert_eq!(shop.files_kept().await, 0);
}

/// The product's name is a word of its own dictionary, which the client draws
/// over the door and in the tab (spec 012): the shop's here, not xlarge's.
#[tokio::test]
async fn the_product_s_name_is_its_own_word() {
    let shop = a_shop().await;
    let (status, words) = shop
        .json(
            Request::builder()
                .uri("/api/v1/i18n/en")
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(words["shell.product"], "The corner shop");
    assert_eq!(words["shell.product_mark"], "CS");
}

/// A door screen offers the way to another door only where the product
/// answers it (spec 012): a shop with no passwords shows no "use a password"
/// on its code screen, and the way to ask for a code stays.
#[tokio::test]
async fn a_door_offers_only_the_doors_the_product_opens() {
    let shop = a_shop().await;
    let (status, screen) = shop
        .json(
            Request::builder()
                .uri("/api/v1/surface/auth.sign-in-with-code")
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    assert!(!drawn.contains("auth.action.use_password"), "{drawn}");
    assert!(!drawn.contains("screen:auth.sign-in\""), "{drawn}");
    assert!(drawn.contains("auth.request_code"), "{drawn}");
    assert!(drawn.contains("auth.sign_in_with_code"), "{drawn}");

    // And under the password door's name, where it is the code screen again,
    // its button does not lead back to itself.
    let (status, screen) = shop
        .json(
            Request::builder()
                .uri("/api/v1/surface/auth.sign-in")
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{screen}");
    assert!(
        !screen.to_string().contains("auth.action.use_password"),
        "{screen}"
    );
}

/// A stranger asking for a screen the product does not serve is sent to the
/// door, not told there is no such screen: the client asks for its home at
/// boot, whatever the product calls it (Yerly, 2026-09-30).
#[tokio::test]
async fn a_stranger_asking_for_any_screen_is_sent_to_the_door() {
    let shop = a_shop().await;
    for screen in ["shell.dashboard", "no.such-screen"] {
        let (status, answer) = shop
            .json(
                Request::builder()
                    .uri(format!("/api/v1/surface/{screen}"))
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await;
        assert_eq!(status, 401, "{screen}: {answer}");
        assert_eq!(answer["code"], "identity.no_session", "{screen}");
        // And told where the shop meets a stranger (spec 029), and the page
        // of its own it sends them to (Yerly's spec 027).
        assert_eq!(answer["params"]["front"], "shop.front", "{answer}");
        assert_eq!(answer["params"]["frontPage"], "/tanitim/", "{answer}");
    }
}

/// A product's own front screen is drawn for a stranger, before the door,
/// with its way to the door; a button to a screen the product does not serve
/// is not drawn (spec 029).
#[tokio::test]
async fn a_stranger_meets_the_product_s_front_screen() {
    let shop = a_shop().await;
    let (status, screen) = shop
        .json(
            Request::builder()
                .uri("/api/v1/surface/shop.front")
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    assert!(drawn.contains("screen:auth.sign-in"), "{drawn}");
    assert!(drawn.contains("shop.text.what"), "{drawn}");
    assert!(!drawn.contains("screen:shop.nowhere"), "{drawn}");
}

/// The platform's account screen offers "Password" only where the product
/// serves the screen it leads to; a shop's people have no passwords (Yerly,
/// spec 029).
#[tokio::test]
async fn a_button_to_a_screen_the_product_does_not_serve_is_not_drawn() {
    let shop = a_shop().await;
    let token = shop.token("owner@example.com").await;
    let (status, screen) = shop
        .json(
            Request::builder()
                .uri("/api/v1/surface/auth.account")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    assert!(!drawn.contains("screen:auth.password"), "{drawn}");
    assert!(drawn.contains("auth.text.delete_account"), "{drawn}");
}

/// A product that serves files but not `files.get` is told so, in its log and
/// as `files.not_served`, rather than every download being a 404 (Yerly,
/// 2026-09-30).
#[tokio::test]
async fn a_download_through_a_registry_with_no_files_get_says_so() {
    let mut shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let (status, picture) = shop
        .upload(&owner, "image/png", "", ONE_PIXEL_PNG.to_vec())
        .await;
    assert_eq!(status, 200, "{picture}");

    let mut registry = Registry::new();
    registry
        .add(
            xlarge_platform::actions::definitions()
                .into_iter()
                .filter(|action| action.name != "files.get"),
        )
        .expect("a registry");
    shop.router = xlarge_door::http::router(xlarge_door::http::Api {
        db: shop.db.clone(),
        files: shop.store.clone(),
        registry,
        served: xlarge_door::workspaces::Served::One(shop.tenant.clone()),
        turns: xlarge_door::workspaces::Turns::default(),
        limits: xlarge_door::Limits::testing(),
        client_header: None,
    });
    let (status, answer) = shop
        .download(picture["id"].as_str().expect("an id"), Some(&owner))
        .await;
    assert_eq!(status, 500);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&answer).expect("json")["code"],
        "files.not_served"
    );
}

/// A product that turns the second step on (spec 031): its own first step
/// opens no session; the door draws the app's set-up for that sign-in and no
/// other, with a QR code and the link it holds; the app's first right code
/// opens a session, and a waiting sign-in can do nothing else meanwhile.
#[tokio::test]
async fn a_product_that_turns_the_second_step_on_gets_it_from_the_door() {
    let shop = a_shop().await;
    let code = identity::request_code(&shop.handle, "owner@example.com")
        .await
        .expect("a code")
        .expect("for a person here");
    let (status, held) = shop
        .action(
            "",
            "auth.sign_in_with_code",
            serde_json::json!({ "email": "owner@example.com", "code": code.code }),
        )
        .await;
    assert_eq!(status, 200, "{held}");
    assert_eq!(held["next"], xlarge_platform::second_step::SET_UP, "{held}");
    let waiting = held["token"].as_str().expect("a token").to_string();

    // Nothing but the second step with it.
    let (status, refused) = shop
        .action(&waiting, "identity.list", serde_json::json!({}))
        .await;
    assert_eq!(status, 401, "{refused}");
    assert_eq!(refused["code"], "identity.second_step_needed");

    // The set-up, for this sign-in and nobody else.
    let screen = format!("screen:{}", xlarge_platform::second_step::SET_UP);
    let (status, _) = shop.action("", &screen, serde_json::json!({})).await;
    assert_eq!(status, 401, "a stranger is shown no app's secret");
    let (status, drawn) = shop.action(&waiting, &screen, serde_json::json!({})).await;
    assert_eq!(status, 200, "{drawn}");
    let model = drawn
        .as_array()
        .expect("messages")
        .iter()
        .find_map(|message| {
            message["updateDataModel"]["value"]["setup"]
                .as_object()
                .cloned()
        })
        .expect("the set-up in the data model");
    let link = model["link"].as_str().expect("a link");
    assert!(
        link.starts_with("otpauth://totp/The%20corner%20shop:owner@example.com?secret="),
        "{link}"
    );
    assert!(model["qr"].as_str().is_some_and(|qr| qr.contains("<svg")));
    assert!(
        drawn.to_string().contains("\"QrCode\""),
        "drawn as a QR code"
    );

    // The app's first right code opens a session.
    let secret: Vec<u8> = {
        let encoded = link
            .split("secret=")
            .nth(1)
            .and_then(|rest| rest.split('&').next());
        let mut bits: u64 = 0;
        let mut count = 0;
        let mut out = Vec::new();
        for c in encoded.expect("a secret").chars() {
            bits = (bits << 5) | "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".find(c).expect("base32") as u64;
            count += 5;
            if count >= 8 {
                count -= 8;
                out.push((bits >> count) as u8);
            }
        }
        out
    };
    let now = xlarge_platform::second_step::step_of(chrono::Utc::now());
    let typed = format!("{:06}", xlarge_platform::second_step::code_at(&secret, now));
    let (status, wrong) = shop
        .action(
            &waiting,
            "auth.second_step",
            serde_json::json!({ "code": "000000" }),
        )
        .await;
    assert_eq!(status, 400, "{wrong}");
    assert_eq!(wrong["field"], "code");
    let (status, granted) = shop
        .action(
            &waiting,
            "auth.second_step",
            serde_json::json!({ "code": typed }),
        )
        .await;
    assert_eq!(status, 200, "{granted}");
    let session = granted["token"].as_str().expect("a session");
    let (status, people) = shop
        .action(session, "identity.list", serde_json::json!({}))
        .await;
    assert_eq!(status, 200, "{people}");
}

/// A read the shop opens to anybody answers with no session, as a stranger and
/// never as the system; a signed-in person reads it too; and a stranger is
/// answered nothing else (spec 032).
#[tokio::test]
async fn a_stranger_reads_what_the_shop_opens_to_anybody_and_nothing_else() {
    let shop = a_shop().await;
    let (status, hours) = shop.stranger("shop.hours", serde_json::json!({})).await;
    assert_eq!(status, 200, "{hours}");
    assert_eq!(hours["open"], "08:00-20:00");
    assert_eq!(hours["askedBy"], "public", "a stranger, not the system");

    let staff = shop.token("staff@example.com").await;
    let (status, hours) = shop
        .action(&staff, "shop.hours", serde_json::json!({}))
        .await;
    assert_eq!(status, 200, "{hours}");
    assert_ne!(
        hours["askedBy"], "public",
        "a person reading it is themselves"
    );

    // Anything not opened to anybody wants a session, as it always did.
    let (status, refused) = shop.stranger("files.list", serde_json::json!({})).await;
    assert_eq!(status, 401, "{refused}");
    assert_eq!(refused["code"], "identity.no_session");
}

/// A stranger past the shop's limit is told to slow down, and the count it
/// keeps holds no address (spec 032).
#[tokio::test]
async fn a_stranger_past_the_shop_s_limit_is_told_to_slow_down() {
    let shop = a_shop().await;
    for _ in 0..STRANGER_CALLS {
        let (status, body) = shop.stranger("shop.hours", serde_json::json!({})).await;
        assert_eq!(status, 200, "{body}");
    }
    let (status, body) = shop.stranger("shop.hours", serde_json::json!({})).await;
    assert_eq!(status, 429, "{body}");
    assert_eq!(body["code"], "door.slow_down");
    assert!(
        body["params"]["minutes"]
            .as_str()
            .and_then(|m| m.parse::<i64>().ok())
            .is_some_and(|m| (1..=15).contains(&m)),
        "{body}"
    );

    let mut kept = shop
        .handle
        .conn()
        .query("SELECT * FROM call_count")
        .await
        .expect("the count");
    let rows: Vec<serde_json::Value> = kept.take(0).expect("rows");
    assert!(!rows.is_empty());
    assert!(
        !serde_json::to_string(&rows)
            .expect("text")
            .contains("unknown"),
        "the caller is kept as a digest: {rows:?}"
    );
}

/// Open to anybody means a read: a registry given a write that says so is not
/// built (spec 032).
#[test]
fn an_open_write_is_never_built() {
    let mut registry = Registry::new();
    let refused = registry
        .add([ActionDef {
            name: "shop.order",
            permission: "shop.public",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Order something with no name",
            personal: &[],
            handler: |_, _| Box::pin(async { Ok(serde_json::Value::Null) }),
        }])
        .expect_err("refused");
    assert_eq!(refused.code, "registry.public_write");
}

/// A guest who brings a tab's code gets a pass to that tab, adds to it and
/// reads it; the chain and the line name the guest by the pass and the tab,
/// and two guests are two names (spec 032).
#[tokio::test]
async fn a_guest_at_a_tab_adds_to_it_and_is_named_by_the_pass() {
    let shop = a_shop().await;
    let (status, refused) = shop.join("t4", "0000").await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "shop.wrong_code");

    let one = shop.pass("t4", "4444").await;
    let two = shop.pass("t4", "4444").await;
    for (pass, what) in [(&one, "tea"), (&two, "simit")] {
        let (status, line) = shop
            .action(pass, "shop.tab_add", serde_json::json!({ "what": what }))
            .await;
        assert_eq!(status, 200, "{line}");
        assert_eq!(line["tab"], "tab:t4");
    }
    let (status, tab) = shop
        .action(&one, "shop.tab_mine", serde_json::json!({}))
        .await;
    assert_eq!(status, 200, "{tab}");
    let lines = tab["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 2, "{tab}");
    let by: Vec<&str> = lines.iter().filter_map(|l| l["by"].as_str()).collect();
    assert!(
        by.iter()
            .all(|b| b.starts_with("guest:") && b.ends_with("@tab:t4")),
        "{by:?}"
    );
    assert_ne!(by[0], by[1], "two guests are two names");

    let entries = xlarge_platform::audit::all(&shop.handle)
        .await
        .expect("the chain");
    let guests: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.action == "shop.tab_add")
        .map(|entry| entry.actor.as_str())
        .collect();
    assert_eq!(guests.len(), 2);
    assert!(
        guests
            .iter()
            .all(|actor| actor.starts_with("guest:") && actor.ends_with("@tab:t4"))
    );
    assert!(!guests.contains(&"system"));
}

/// **A guest pass touches only its own tab's lines, and one tab's pass does
/// nothing at another** (spec 032).
#[tokio::test]
async fn a_pass_touches_only_its_own_tab() {
    let shop = a_shop().await;
    let at_four = shop.pass("t4", "4444").await;
    for action in ["shop.tab_add", "shop.tab_mine"] {
        let (status, refused) = shop
            .action(
                &at_four,
                action,
                serde_json::json!({ "record": "tab:t5", "what": "tea" }),
            )
            .await;
        assert_eq!(status, 403, "{action}: {refused}");
        assert_eq!(refused["code"], "guest.not_yours");
    }
    // Named as its own tab, it is answered as usual.
    let (status, mine) = shop
        .action(
            &at_four,
            "shop.tab_mine",
            serde_json::json!({ "record": "tab:t4" }),
        )
        .await;
    assert_eq!(status, 200, "{mine}");
    assert_eq!(mine["tab"], "tab:t4");
    // Nothing was added to table five.
    let owner = shop.token("owner@example.com").await;
    let (_, five) = shop
        .action(&owner, "shop.tab", serde_json::json!({ "id": "t5" }))
        .await;
    assert_eq!(five["lines"].as_array().map(Vec::len), Some(0), "{five}");
}

/// A pass calls only `.guest` actions (and what is open to anybody), and a
/// `.guest` action answers only a pass, the owner's session included.
#[tokio::test]
async fn a_pass_and_a_guest_action_are_for_each_other_alone() {
    let shop = a_shop().await;
    let pass = shop.pass("t4", "4444").await;
    for action in ["shop.tab", "files.list", "notify.ticket"] {
        let (status, refused) = shop
            .action(&pass, action, serde_json::json!({ "id": "tab:t4" }))
            .await;
        assert_eq!(status, 403, "{action}: {refused}");
        assert_eq!(refused["code"], "guest.not_allowed", "{action}");
    }
    let (status, hours) = shop
        .action(&pass, "shop.hours", serde_json::json!({}))
        .await;
    assert_eq!(
        status, 200,
        "what is open to anybody is open to a guest: {hours}"
    );

    let owner = shop.token("owner@example.com").await;
    let (status, refused) = shop
        .action(
            &owner,
            "shop.tab_add",
            serde_json::json!({ "record": "tab:t4", "what": "tea" }),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "guest.only_for_a_guest");
}

/// **When a pass has expired, it reads nothing**; and closing the tab ends
/// every pass for it at once (spec 032).
#[tokio::test]
async fn an_expired_or_ended_pass_reads_nothing() {
    let shop = a_shop().await;
    let expired = shop.pass("t4", "4444").await;
    shop.handle
        .conn()
        .query("UPDATE session SET expires_at = time::now() - 1s WHERE token_hash = $hash")
        .bind(("hash", identity::digest_of(&expired)))
        .await
        .expect("the clock moved")
        .check()
        .expect("moved");
    let (status, refused) = shop
        .action(&expired, "shop.tab_mine", serde_json::json!({}))
        .await;
    assert_eq!(status, 401, "{refused}");
    assert_eq!(refused["code"], "identity.no_session");

    let at_four = shop.pass("t4", "4444").await;
    let at_five = shop.pass("t5", "5555").await;
    let owner = shop.token("owner@example.com").await;
    let (status, closed) = shop
        .action(&owner, "shop.tab_close", serde_json::json!({ "id": "t4" }))
        .await;
    assert_eq!(status, 200, "{closed}");
    assert_eq!(
        closed["ended"], 1,
        "the expired pass had already ended itself"
    );
    for action in ["shop.tab_mine", "shop.tab_add"] {
        let (status, refused) = shop
            .action(&at_four, action, serde_json::json!({ "what": "tea" }))
            .await;
        assert_eq!(status, 401, "{action}: {refused}");
    }
    // Another tab's guest goes on.
    let (status, _) = shop
        .action(&at_five, "shop.tab_mine", serde_json::json!({}))
        .await;
    assert_eq!(status, 200);
    // And a closed tab takes no new guest.
    let (status, refused) = shop.join("t4", "4444").await;
    assert_eq!(status, 400, "{refused}");
}

/// Two passes behind one address are counted apart: one refused for tapping
/// too fast leaves the other answered (spec 032).
#[tokio::test]
async fn two_guests_behind_one_address_are_counted_apart() {
    let shop = a_shop().await;
    let fast = shop.pass("t4", "4444").await;
    let calm = shop.pass("t4", "4444").await;
    for _ in 0..GUEST_CALLS {
        let (status, body) = shop
            .action(&fast, "shop.tab_mine", serde_json::json!({}))
            .await;
        assert_eq!(status, 200, "{body}");
    }
    let (status, refused) = shop
        .action(&fast, "shop.tab_mine", serde_json::json!({}))
        .await;
    assert_eq!(status, 429, "{refused}");
    assert_eq!(refused["code"], "door.slow_down");
    let (status, body) = shop
        .action(&calm, "shop.tab_mine", serde_json::json!({}))
        .await;
    assert_eq!(status, 200, "{body}");
}

/// What a stream says next, or `None` if it says nothing for `wait`.
async fn next_said(
    body: &mut (
             impl futures::Stream<Item = std::result::Result<axum::body::Bytes, axum::Error>> + Unpin
         ),
    wait: std::time::Duration,
) -> Option<String> {
    use futures::StreamExt;
    match tokio::time::timeout(wait, body.next()).await {
        Ok(Some(Ok(chunk))) => Some(String::from_utf8_lossy(&chunk).to_string()),
        _ => None,
    }
}

/// Whether a stream ends within `wait`, reading past whatever it still says.
async fn ends_within(
    body: &mut (
             impl futures::Stream<Item = std::result::Result<axum::body::Bytes, axum::Error>> + Unpin
         ),
    wait: std::time::Duration,
) -> bool {
    use futures::StreamExt;
    let until = tokio::time::Instant::now() + wait;
    // bounded: every turn waits on `until`, and past it the loop returns.
    loop {
        match tokio::time::timeout_at(until, body.next()).await {
            Ok(Some(_)) => continue,
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

/// Somebody behind the counter following a tab is told of a line added to it,
/// and of nothing at another tab; what they are told is the tab's name and
/// nothing of the line (spec 032).
#[tokio::test]
async fn a_follower_is_told_when_their_tab_changes_and_of_no_other() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let at_four = shop.pass("t4", "4444").await;
    let at_five = shop.pass("t5", "5555").await;

    let response = shop.follow(Some(&owner), None, "tab:t4", "shop.tab").await;
    assert_eq!(response.status().as_u16(), 200);
    let mut body = response.into_body().into_data_stream();

    let (status, _) = shop
        .action(
            &at_five,
            "shop.tab_add",
            serde_json::json!({ "what": "water" }),
        )
        .await;
    assert_eq!(status, 200);
    let short = std::time::Duration::from_millis(400);
    assert_eq!(
        next_said(&mut body, short).await,
        None,
        "table five is not table four"
    );

    let (status, _) = shop
        .action(
            &at_four,
            "shop.tab_add",
            serde_json::json!({ "what": "secret tea" }),
        )
        .await;
    assert_eq!(status, 200);
    let said = next_said(&mut body, xlarge_platform::db::TEST_BUDGET)
        .await
        .expect("told within a second or so");
    assert!(
        said.contains("event: changed") && said.contains("tab:t4"),
        "{said}"
    );
    assert!(
        !said.contains("secret tea"),
        "a change is a name, never a row: {said}"
    );
}

/// A change made between a screen being drawn and its stream listening is the
/// stream's first event, once; nothing changed, nothing is said; and a stream
/// that sends no `seen` is followed as before (spec 140).
#[tokio::test]
async fn a_change_before_the_stream_listened_is_its_first_event_and_only_once() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let at_four = shop.pass("t4", "4444").await;
    let short = std::time::Duration::from_millis(400);
    let long = xlarge_platform::db::TEST_BUDGET;
    // What the screen saw: the follow read, asked as the door asks it.
    let (status, drawn) = shop
        .action(
            &owner,
            "shop.tab",
            serde_json::json!({ "id": "t4", "record": "tab:t4" }),
        )
        .await;
    assert_eq!(status, 200, "{drawn}");
    let seen = xlarge_door::http::seen_of(&drawn);

    // Nothing changed since: nothing is said.
    let mut quiet = shop
        .follow_seen(&owner, "tab:t4", "shop.tab", &seen)
        .await
        .into_body()
        .into_data_stream();
    assert_eq!(next_said(&mut quiet, short).await, None, "nothing changed");

    // A line added after the drawing and before the stream: told at once,
    // and once.
    let (status, _) = shop
        .action(
            &at_four,
            "shop.tab_add",
            serde_json::json!({ "what": "water" }),
        )
        .await;
    assert_eq!(status, 200);
    let mut told = shop
        .follow_seen(&owner, "tab:t4", "shop.tab", &seen)
        .await
        .into_body()
        .into_data_stream();
    let said = next_said(&mut told, long).await.expect("told at once");
    assert!(
        said.contains("event: changed") && said.contains("tab:t4"),
        "{said}"
    );
    assert_eq!(next_said(&mut told, short).await, None, "told once");

    // An answer that differs at every opening is told once an opening, and
    // never again on its own: no loop.
    for _ in 0..2 {
        let mut opened = shop
            .follow_seen(&owner, "tab:t4", "shop.tab", "not-what-it-saw")
            .await
            .into_body()
            .into_data_stream();
        assert!(
            next_said(&mut opened, long).await.is_some(),
            "told on opening"
        );
        assert_eq!(next_said(&mut opened, short).await, None, "and once");
    }

    // No `seen`: followed as before, told of nothing until something changes.
    let mut before = shop
        .follow(Some(&owner), None, "tab:t4", "shop.tab")
        .await
        .into_body()
        .into_data_stream();
    assert_eq!(next_said(&mut before, short).await, None, "as before");
}

/// A follower whose read the module stops answering is let go within a
/// pulse, though the person, their role and their session all stay: a staff
/// member taken off one business keeps working at another (Yerly's P3 audit,
/// 2026-10-08).
#[tokio::test]
async fn a_follower_the_module_no_longer_lets_read_is_let_go() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let response = shop.follow(Some(&owner), None, "tab:t4", "shop.tab").await;
    assert_eq!(response.status().as_u16(), 200);
    let mut four = response.into_body().into_data_stream();
    let response = shop.follow(Some(&owner), None, "tab:t5", "shop.tab").await;
    assert_eq!(response.status().as_u16(), 200);
    let mut five = response.into_body().into_data_stream();

    let (status, closed) = shop
        .action(
            &owner,
            "shop.counter_close",
            serde_json::json!({ "id": "t4" }),
        )
        .await;
    assert_eq!(status, 200, "{closed}");
    assert!(
        ends_within(&mut four, xlarge_platform::db::TEST_BUDGET).await,
        "the read says no, so the stream ends"
    );
    // The other tab's stream, which the shop still lets them read, goes on.
    assert!(!ends_within(&mut five, std::time::Duration::from_millis(300)).await);
    // And following it again is refused in the shop's words.
    let response = shop.follow(Some(&owner), None, "tab:t4", "shop.tab").await;
    assert_eq!(response.status().as_u16(), 403);
}

/// Who may not read a tab cannot follow it: nobody, a guest of another tab,
/// a staff member through the guest's read, a guest through the counter's;
/// and only a declared record, through a declared read, is followed at all.
#[tokio::test]
async fn who_may_not_read_a_tab_cannot_follow_it() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let staff = shop.token("staff@example.com").await;
    let at_four = shop.pass("t4", "4444").await;
    let at_five = shop.pass("t5", "5555").await;

    let cases = [
        (None, "tab:t4", "shop.tab", 401, "identity.no_session"),
        (
            Some(&at_five),
            "tab:t4",
            "shop.tab_mine",
            403,
            "guest.not_yours",
        ),
        (
            Some(&at_four),
            "tab:t4",
            "shop.tab",
            403,
            "guest.not_allowed",
        ),
        (
            Some(&staff),
            "tab:t4",
            "shop.tab_mine",
            403,
            "guest.only_for_a_guest",
        ),
        (
            Some(&owner),
            "item:shown",
            "shop.tab",
            404,
            "follow.not_followable",
        ),
        (
            Some(&owner),
            "tab:t4",
            "shop.hours",
            404,
            "follow.not_followable",
        ),
    ];
    for (token, record, read, status, code) in cases {
        let response = shop
            .follow(token.map(String::as_str), None, record, read)
            .await;
        assert_eq!(response.status().as_u16(), status, "{record} via {read}");
        let body = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .expect("a body");
        let refused: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(refused["code"], code, "{record} via {read}");
    }
    // And a staff member following the counter's way is let in.
    let response = shop.follow(Some(&staff), None, "tab:t4", "shop.tab").await;
    assert_eq!(response.status().as_u16(), 200);
}

/// **A guest's stream closes when the tab closes or the pass runs out**: a
/// browser follows with a one-minute ticket bound to the pass, and when the
/// pass is over, so is the stream, within the door's pulse (spec 032).
#[tokio::test]
async fn a_guest_s_stream_closes_when_the_tab_closes_or_the_pass_runs_out() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let at_four = shop.pass("t4", "4444").await;
    let other = shop.pass("t4", "4444").await;

    let (status, issued) = shop
        .action(&at_four, "notify.guest_ticket", serde_json::json!({}))
        .await;
    assert_eq!(status, 200, "{issued}");
    let ticket = issued["ticket"].as_str().expect("a ticket");
    let response = shop
        .follow(None, Some(ticket), "tab:t4", "shop.tab_mine")
        .await;
    assert_eq!(response.status().as_u16(), 200);
    let mut body = response.into_body().into_data_stream();
    let (status, _) = shop
        .action(&other, "shop.tab_add", serde_json::json!({ "what": "tea" }))
        .await;
    assert_eq!(status, 200);
    let said = next_said(&mut body, xlarge_platform::db::TEST_BUDGET).await;
    assert!(said.is_some_and(|said| said.contains("changed")));

    let (status, _) = shop
        .action(&owner, "shop.tab_close", serde_json::json!({ "id": "t4" }))
        .await;
    assert_eq!(status, 200);
    assert!(
        ends_within(&mut body, xlarge_platform::db::TEST_BUDGET).await,
        "a closed tab lets nobody go on listening"
    );

    // A pass that runs out ends its stream the same way.
    let at_five = shop.pass("t5", "5555").await;
    let response = shop
        .follow(Some(&at_five), None, "tab:t5", "shop.tab_mine")
        .await;
    assert_eq!(response.status().as_u16(), 200);
    let mut body = response.into_body().into_data_stream();
    shop.handle
        .conn()
        .query("UPDATE session SET expires_at = time::now() - 1s WHERE token_hash = $hash")
        .bind(("hash", identity::digest_of(&at_five)))
        .await
        .expect("the clock moved")
        .check()
        .expect("moved");
    assert!(
        ends_within(&mut body, xlarge_platform::db::TEST_BUDGET).await,
        "an expired pass lets nobody go on listening"
    );
}

/// How many live queries the database holds on a table.
async fn lives_on(handle: &Handle, table: &str) -> usize {
    let mut info = handle
        .conn()
        .query(format!("INFO FOR TABLE {table}"))
        .await
        .expect("info");
    let info: Option<serde_json::Value> = info.take(0).expect("info");
    info.and_then(|info| info["lives"].as_object().map(serde_json::Map::len))
        .unwrap_or(0)
}

/// Everybody following one tab shares one live query on its lines, and the
/// last to leave ends it (spec 032): a line is one notification however many
/// phones are at the table.
#[tokio::test]
async fn followers_of_one_tab_share_one_query_and_the_last_ends_it() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    assert_eq!(lives_on(&shop.handle, "tab_line").await, 0);
    let mut followers = Vec::new();
    for _ in 0..3 {
        let response = shop.follow(Some(&owner), None, "tab:t4", "shop.tab").await;
        assert_eq!(response.status().as_u16(), 200);
        followers.push(response.into_body().into_data_stream());
    }
    let five = shop.follow(Some(&owner), None, "tab:t5", "shop.tab").await;
    assert_eq!(
        lives_on(&shop.handle, "tab_line").await,
        2,
        "one for t4, one for t5"
    );

    // Each is told.
    let pass = shop.pass("t4", "4444").await;
    let (status, _) = shop
        .action(&pass, "shop.tab_add", serde_json::json!({ "what": "tea" }))
        .await;
    assert_eq!(status, 200);
    for body in &mut followers {
        let said = next_said(body, xlarge_platform::db::TEST_BUDGET).await;
        assert!(said.is_some_and(|said| said.contains("changed")));
    }

    drop(followers);
    drop(five);
    let until = tokio::time::Instant::now() + xlarge_platform::db::TEST_BUDGET;
    // bounded: every turn checks `until`, and past it the loop breaks.
    loop {
        let left = lives_on(&shop.handle, "tab_line").await;
        if left == 0 || tokio::time::Instant::now() > until {
            assert_eq!(left, 0, "the last to leave ends the query");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A screen that follows its record says so in its data: the record as
/// `table:id` and the read it is read with, for the client to follow (spec
/// 032), and what it saw of it (spec 140).
#[tokio::test]
async fn a_screen_that_follows_its_tab_says_what_to_follow() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let (status, messages) = shop
        .action(
            &owner,
            "screen:shop.tab-card",
            serde_json::json!({ "id": "t4" }),
        )
        .await;
    assert_eq!(status, 200, "{messages}");
    let model = messages
        .as_array()
        .expect("messages")
        .iter()
        .find_map(|message| {
            let update = &message["updateDataModel"];
            (update["path"] == "/").then(|| update["value"].clone())
        })
        .expect("a data model");
    let (_, read) = shop
        .action(
            &owner,
            "shop.tab",
            serde_json::json!({ "id": "t4", "record": "tab:t4" }),
        )
        .await;
    assert_eq!(
        model["_follow"],
        serde_json::json!({
            "record": "tab:t4",
            "read": "shop.tab",
            "seen": xlarge_door::http::seen_of(&read),
        }),
        "{model}"
    );
}

// Only the disconnect walk uses these two markers in the shop fixture.
#[derive(Default)]
struct Cut {
    paused: tokio::sync::Notify,
    release: tokio::sync::Notify,
    disconnected: tokio::sync::Notify,
}
static BEFORE: std::sync::LazyLock<Cut> = std::sync::LazyLock::new(Cut::default);
static AFTER: std::sync::LazyLock<Cut> = std::sync::LazyLock::new(Cut::default);

struct SignalOnDrop<'a>(&'a tokio::sync::Notify);
impl Drop for SignalOnDrop<'_> {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

impl Cut {
    async fn pause(&self) {
        self.paused.notify_one();
        self.release.notified().await;
    }
}

#[tokio::test]
async fn once_finishes_when_the_socket_closes_before_the_write() {
    cut_write(&BEFORE, "cut-before").await;
}

#[tokio::test]
async fn once_finishes_when_the_socket_closes_after_the_write() {
    cut_write(&AFTER, "cut-after").await;
}

async fn cut_write(cut: &'static Cut, key: &str) {
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::timeout;
    use xlarge_platform::db::TEST_BUDGET;

    let shop = a_shop().await;
    let pass = shop.pass("t4", "4444").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let address = listener.local_addr().expect("address");
    let router = shop.router.clone().layer(axum::middleware::from_fn(
        move |request, next: axum::middleware::Next| async move {
            let _connection = SignalOnDrop(&cut.disconnected);
            next.run(request).await
        },
    ));
    let server = tokio::spawn(async move { axum::serve(listener, router).await });

    let input = serde_json::json!({ "what": key });
    let body = serde_json::json!({ "surfaceId": "", "action": "shop.tab_add", "context": input });
    let request = format!(
        "POST /api/v1/action HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nAuthorization: Bearer {pass}\r\nIdempotency-Key: {key}\r\nContent-Length: {}\r\n\r\n{body}",
        body.to_string().len()
    );
    let mut socket = TcpStream::connect(address).await.expect("connect");
    socket.write_all(request.as_bytes()).await.expect("send");
    timeout(TEST_BUDGET, cut.paused.notified())
        .await
        .expect("write started");
    drop(socket);
    timeout(TEST_BUDGET, cut.disconnected.notified())
        .await
        .expect("handler dropped");
    cut.release.notify_one();
    // The same drain the server awaits on shutdown must include this
    // write even though no HTTP handler is waiting for its answer.
    timeout(TEST_BUDGET, xlarge_platform::once::drain())
        .await
        .expect("the disconnected write settled");
    let (status, answer) = shop.action_once(&pass, key, "shop.tab_add", input).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["repeated"], true);
    let lines = shop.lines_at("t4").await;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["id"], answer["id"]);
    assert_eq!(lines[0]["what"], key);
    server.abort();
}

#[tokio::test]
async fn once_keeps_the_key_on_panic_after_an_insert() {
    let shop = a_shop().await;
    let pass = shop.pass("t4", "4444").await;
    let input = serde_json::json!({"what":"panic-after"});
    let (status, _) = shop
        .action_once(&pass, "panic", "shop.tab_add", input.clone())
        .await;
    assert_eq!(status, 500);
    let (status, answer) = shop
        .action_once(&pass, "panic", "shop.tab_add", input)
        .await;
    assert_eq!(shop.lines_at("t4").await.len(), 1);
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["code"], "once.in_flight");
}

// Only the workspace walk below holds counter writes. The running permit
// drops on cancellation too, so the count measures live work, not starts.
static RUNNING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(100);
static STARTED: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(0);
static RELEASE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(0);

#[tokio::test]
async fn workspace_turns_bound_keyed_writes_after_callers_leave() {
    use xlarge_door::workspaces::{IN_FLIGHT, Served, Turns};
    use xlarge_platform::db::TEST_BUDGET;
    let shop = a_shop().await;
    let token = shop.token("owner@example.com").await;
    let turns = Turns::default();
    let permits = turns.of(&shop.tenant, true);
    let router = xlarge_door::http::router(xlarge_door::http::Api {
        db: shop.db.clone(),
        files: shop.store.clone(),
        registry: Shop.registry().expect("a registry"),
        served: Served::ByHost {
            domain: "lab.test".into(),
        },
        turns,
        limits: xlarge_door::Limits::testing(),
        client_header: None,
    });
    let mut counts = Vec::new();
    // First, an unkeyed control. Then five waves with distinct keys.
    for wave in 0..=5 {
        let mut callers = tokio::task::JoinSet::new();
        for n in 0..20 {
            let mut request = Request::builder()
                .method("POST")
                .uri("/api/v1/action")
                .header("host", "corner.lab.test")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"));
            if wave > 0 {
                request = request.header("idempotency-key", format!("held-{wave}-{n}"));
            }
            let body = serde_json::json!({
                "surfaceId": "", "action": "shop.counter_close", "context": { "hold": true }
            });
            callers.spawn(
                router
                    .clone()
                    .oneshot(request.body(Body::from(body.to_string())).expect("request")),
            );
        }
        // Each caller either entered the handler or waited out its turn.
        tokio::time::timeout(TEST_BUDGET, async {
            for _ in 0..20 {
                tokio::select! {
                    start = STARTED.acquire() => start.expect("started").forget(),
                    result = callers.join_next() => {
                        let response = result.expect("caller").expect("task").expect("response");
                        assert_eq!(response.status(), 429);
                        let body = axum::body::to_bytes(response.into_body(), 4096).await.expect("body");
                        let error: serde_json::Value = serde_json::from_slice(&body).expect("error");
                        assert_eq!(error["code"], "workspace.busy");
                    }
                }
            }
        }).await.expect("all calls accounted for");
        callers.shutdown().await;
        counts.push(100 - RUNNING.available_permits());
    }
    RELEASE.add_permits(100);
    tokio::time::timeout(TEST_BUDGET, xlarge_platform::once::drain())
        .await
        .expect("settled");
    assert_eq!(
        counts,
        [0, IN_FLIGHT, IN_FLIGHT, IN_FLIGHT, IN_FLIGHT, IN_FLIGHT]
    );
    assert_eq!(permits.available_permits(), IN_FLIGHT);
}

/// A line sent twice with one retry key lands once, and both answers name the
/// same line; the key for another action is refused (spec 032).
#[tokio::test]
async fn a_line_sent_twice_with_one_key_lands_once() {
    let shop = a_shop().await;
    let pass = shop.pass("t4", "4444").await;
    let what = serde_json::json!({ "what": "one simit" });
    let (status, first) = shop
        .action_once(&pass, "key-1", "shop.tab_add", what.clone())
        .await;
    assert_eq!(status, 200, "{first}");
    let (status, again) = shop
        .action_once(&pass, "key-1", "shop.tab_add", what.clone())
        .await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["id"], first["id"], "the same line, named twice");
    assert_eq!(again["repeated"], true);
    assert_eq!(shop.lines_at("t4").await.len(), 1);

    // The same key from another guest is another key.
    let other = shop.pass("t4", "4444").await;
    let (status, theirs) = shop
        .action_once(&other, "key-1", "shop.tab_add", what)
        .await;
    assert_eq!(status, 200, "{theirs}");
    assert_ne!(theirs["id"], first["id"]);
    assert_eq!(shop.lines_at("t4").await.len(), 2);

    // A key is for one action.
    let owner = shop.token("owner@example.com").await;
    let (status, _) = shop
        .action_once(
            &owner,
            "key-2",
            "shop.tab_close",
            serde_json::json!({ "id": "t5" }),
        )
        .await;
    assert_eq!(status, 200);
    let (status, refused) = shop
        .action_once(&owner, "key-2", "files.attach", serde_json::json!({}))
        .await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "once.other_action");
}

/// **The retry key's record holds no request**: the key, the caller, the
/// action and the outcome only, and it is gone after a day (spec 032).
#[tokio::test]
async fn the_retry_key_s_record_holds_no_request_and_lasts_a_day() {
    let shop = a_shop().await;
    let pass = shop.pass("t4", "4444").await;
    let (status, _) = shop
        .action_once(
            &pass,
            "phone-key",
            "shop.tab_add",
            serde_json::json!({ "what": "Ayse 0532 000 00 00" }),
        )
        .await;
    assert_eq!(status, 200);
    let mut kept = shop
        .handle
        .conn()
        .query("SELECT * FROM retry_key")
        .await
        .expect("the keys");
    let rows: Vec<serde_json::Value> = kept.take(0).expect("rows");
    assert_eq!(rows.len(), 1);
    // The clock's digits are not the request. A moment whose text contains
    // 0532 used to look like the phone number this call sent.
    let mut without_the_clock = rows[0].as_object().expect("a row").clone();
    without_the_clock.remove("at");
    without_the_clock.remove("at_ns");
    let text = serde_json::to_string(&without_the_clock).expect("text");
    // The number is asked for with its space: the record's own id is hex, and
    // its digits can hold 0532 by chance.
    for what_was_sent in ["Ayse", "0532 000", "phone-key", "guest:"] {
        assert!(!text.contains(what_was_sent), "{what_was_sent} in {text}");
    }
    let mut fields: Vec<&String> = rows[0].as_object().expect("a row").keys().collect();
    fields.sort();
    assert_eq!(fields, ["action", "at", "at_ns", "done", "id", "written"]);

    // A day later, the next key clears it.
    shop.handle
        .conn()
        .query("UPDATE retry_key SET at = time::now() - 2d")
        .await
        .expect("a day passed")
        .check()
        .expect("passed");
    let (status, _) = shop
        .action_once(
            &pass,
            "next-key",
            "shop.tab_add",
            serde_json::json!({ "what": "tea" }),
        )
        .await;
    assert_eq!(status, 200);
    // A write clears nothing: the server's sweeper does (`door::sweep`).
    xlarge_platform::door::sweep(&shop.handle, chrono::Utc::now())
        .await
        .expect("swept");
    let mut kept = shop
        .handle
        .conn()
        .query("SELECT VALUE action FROM retry_key")
        .await
        .expect("the keys");
    let left: Vec<String> = kept.take(0).expect("rows");
    assert_eq!(left.len(), 1, "only the new one");
}

/// Guests adding at the same moment all land, once each (spec 032).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guests_adding_at_once_all_land_once_each() {
    let shop = std::sync::Arc::new(a_shop().await);
    let mut passes = Vec::new();
    for _ in 0..6 {
        passes.push(shop.pass("t4", "4444").await);
    }
    let mut all = Vec::new();
    for (n, pass) in passes.into_iter().enumerate() {
        let shop = shop.clone();
        all.push(tokio::spawn(async move {
            let key = format!("line-{n}");
            let what = serde_json::json!({ "what": format!("dish {n}") });
            // Each sent twice, the way a phone on a bad connection does.
            let first = shop.action_once(&pass, &key, "shop.tab_add", what.clone());
            let again = shop.action_once(&pass, &key, "shop.tab_add", what);
            let (first, again) = tokio::join!(first, again);
            (first, again)
        }));
    }
    for one in all {
        let (first, again) = one.await.expect("a guest");
        // Which of the two the database took first is its business: one
        // wrote, and the other was told it was a repeat or still running.
        let answers = [first, again];
        assert!(
            answers.iter().any(|(status, _)| *status == 200),
            "{answers:?}"
        );
        for (status, said) in &answers {
            assert!(
                *status == 200 || said["code"] == "once.in_flight",
                "{status}: {said}"
            );
        }
    }
    let lines = shop.lines_at("t4").await;
    let mut dishes: Vec<&str> = lines.iter().filter_map(|l| l["what"].as_str()).collect();
    dishes.sort();
    assert_eq!(
        dishes,
        ["dish 0", "dish 1", "dish 2", "dish 3", "dish 4", "dish 5"]
    );
}

/// Two orders of the same thing with two keys are two orders; the same order
/// sent again with its key is one (Yerly Tech, 2026-10-05: a client draws a new
/// key for every new intent).
#[tokio::test]
async fn two_keys_are_two_orders_and_one_key_sent_again_is_one() {
    let shop = a_shop().await;
    let pass = shop.pass("t4", "4444").await;
    let tea = serde_json::json!({ "what": "tea" });
    // Drawn fresh for each intent, as a client draws them.
    let first = xlarge_platform::ids::new_id();
    let second = xlarge_platform::ids::new_id();
    for key in [&first, &second, &first] {
        let (status, said) = shop
            .action_once(&pass, key, "shop.tab_add", tea.clone())
            .await;
        assert_eq!(status, 200, "{said}");
    }
    assert_eq!(shop.lines_at("t4").await.len(), 2, "two teas, not three");
}

/// A second door on the same workspace: another server, with connections of
/// its own to the same database.
fn another_door(shop: &Fixture, db: Db) -> axum::Router {
    xlarge_door::http::router(xlarge_door::http::Api {
        db,
        files: shop.store.clone(),
        registry: Shop.registry().expect("a registry"),
        served: xlarge_door::workspaces::Served::One(shop.tenant.clone()),
        turns: xlarge_door::workspaces::Turns::default(),
        limits: xlarge_door::Limits::default(),
        client_header: None,
    })
}

/// **Thirty guests at one table, over two doors, on a real SurrealDB** (spec
/// 032): every line lands once though each is sent twice, and every guest
/// following the table is told after the last line, whichever door it was
/// written through — one of them a phone that reads nothing until the end,
/// which must cost the others nothing (it used to: SurrealDB closed the
/// connection everybody shared, and their writes failed with "Connection
/// reset").
///
/// A rehearsal, not a test: it needs a database server, which
/// `just rehearse table` starts and names in `XLARGE_REHEARSAL_DB`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a rehearsal: just rehearse table"]
async fn a_full_table_over_two_doors() {
    use futures::StreamExt;
    const GUESTS: usize = 30;
    const LINES_EACH: usize = 3;
    let endpoint = std::env::var("XLARGE_REHEARSAL_DB").expect("XLARGE_REHEARSAL_DB");
    let credentials = || {
        Some(xlarge_platform::db::Credentials {
            username: std::env::var("XLARGE_DB_USER").expect("XLARGE_DB_USER"),
            password: std::env::var("XLARGE_DB_PASS").expect("XLARGE_DB_PASS"),
            level: xlarge_platform::db::Level::Root,
        })
    };
    let one = Db::connect_as(&endpoint, "rehearsal", credentials())
        .await
        .expect("the first door's database");
    let two = Db::connect_as(&endpoint, "rehearsal", credentials())
        .await
        .expect("the second door's database");
    let shop = std::sync::Arc::new(a_shop_on(one, xlarge_door::Limits::default()).await);
    let doors = [shop.router.clone(), another_door(&shop, two)];

    // Thirty guests join, half through each door, and each follows the table
    // through the other door from the one it writes through.
    let mut guests = Vec::new();
    for n in 0..GUESTS {
        guests.push((n, shop.pass("t4", "4444").await));
    }
    let mut followers = Vec::new();
    for (n, pass) in &guests {
        let response = doors[(n + 1) % 2]
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/follow?record=tab:t4&read=shop.tab_mine")
                    .header("authorization", format!("Bearer {pass}"))
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("an answer");
        assert_eq!(response.status().as_u16(), 200, "guest {n} follows");
        followers.push(response.into_body().into_data_stream());
    }

    // Thirty phones, one live query on the lines per door.
    assert_eq!(lives_on(&shop.handle, "tab_line").await, 2);

    // Every follower but one reads as it goes, as a phone at the table does;
    // the last reads nothing until the end.
    let mut slow_phone = followers.pop().expect("a follower");
    let mut told = Vec::new();
    for mut stream in followers {
        let times = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        told.push(times.clone());
        tokio::spawn(async move {
            while let Some(Ok(chunk)) = stream.next().await {
                if String::from_utf8_lossy(&chunk).contains("event: changed") {
                    times
                        .lock()
                        .expect("times")
                        .push(tokio::time::Instant::now());
                }
            }
        });
    }

    let last_guest = guests
        .last()
        .map(|(_, pass)| pass.clone())
        .expect("a guest");
    let started = std::time::Instant::now();
    let mut writing = Vec::new();
    for (n, pass) in guests {
        let door = doors[n % 2].clone();
        writing.push(tokio::spawn(async move {
            let mut answered = Vec::new();
            for line in 0..LINES_EACH {
                let key = xlarge_platform::ids::new_id();
                let body = serde_json::json!({
                    "surfaceId": "",
                    "action": "shop.tab_add",
                    "context": { "what": format!("guest {n} line {line}") },
                })
                .to_string();
                // Each line sent twice, as a phone on a bad connection does.
                for _ in 0..2 {
                    let response = door
                        .clone()
                        .oneshot(
                            Request::builder()
                                .method("POST")
                                .uri("/api/v1/action")
                                .header("content-type", "application/json")
                                .header("authorization", format!("Bearer {pass}"))
                                .header("idempotency-key", &key)
                                .body(Body::from(body.clone()))
                                .expect("a request"),
                        )
                        .await
                        .expect("an answer");
                    let status = response.status().as_u16();
                    if status != 200 {
                        let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                            .await
                            .unwrap_or_default();
                        println!(
                            "guest {n} line {line}: {status} {}",
                            String::from_utf8_lossy(&body)
                        );
                    }
                    answered.push(status);
                }
            }
            answered
        }));
    }
    let mut statuses = std::collections::BTreeMap::new();
    for one in writing {
        for status in one.await.expect("a guest") {
            *statuses.entry(status).or_insert(0) += 1;
        }
    }
    let written = started.elapsed();
    println!("answers: {statuses:?} in {written:?}");
    assert!(
        statuses
            .keys()
            .all(|status| *status == 200 || *status == 409),
        "{statuses:?}"
    );

    let lines = shop.lines_at("t4").await;
    let mut said: Vec<&str> = lines.iter().filter_map(|l| l["what"].as_str()).collect();
    said.sort_unstable();
    let before = said.len();
    said.dedup();
    assert_eq!(before, said.len(), "a line landed twice");
    assert_eq!(said.len(), GUESTS * LINES_EACH, "every line, once");

    // The last line, written once every other has been answered: every
    // follower reading as it goes is told after it, and so, when it finally
    // reads, is the one that read nothing.
    let marked = tokio::time::Instant::now();
    let (status, _) = shop
        .action(
            &last_guest,
            "shop.tab_add",
            serde_json::json!({ "what": "the last line" }),
        )
        .await;
    assert_eq!(status, 200);
    let until = marked + xlarge_platform::db::TEST_BUDGET;
    // bounded: every turn waits for `until` at most, and past it the loop breaks.
    loop {
        let behind = told
            .iter()
            .filter(|times| times.lock().expect("times").iter().all(|at| *at < marked))
            .count();
        if behind == 0 || tokio::time::Instant::now() > until {
            assert_eq!(
                behind, 0,
                "{behind} followers were not told of the last line"
            );
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let slowest = told
        .iter()
        .filter_map(|times| times.lock().expect("times").iter().copied().max())
        .max()
        .map(|at| at - marked);
    let slow = next_said(&mut slow_phone, xlarge_platform::db::TEST_BUDGET)
        .await
        .expect("the phone that read nothing is told when it reads");
    assert!(slow.contains("event: changed"), "{slow}");
    assert_eq!(shop.lines_at("t4").await.len(), GUESTS * LINES_EACH + 1);
    println!(
        "{} lines from {GUESTS} guests over two doors, each sent twice, in {written:?}; \
         the last line reached all {} followers reading as they go within {slowest:?}, \
         and the one that read nothing when it read",
        GUESTS * LINES_EACH,
        told.len(),
    );
}

/// **Thirty guests start following one table at the same moment, over two
/// doors, on a real SurrealDB, round after round** (Yerly, 2026-10-06: six to
/// ten of thirty were answered `db.conflict`). Every one is let in: on each
/// door the first opens the live queries and the others wait for it and join
/// them, and a door that collides with the other on the database's catalogue
/// opens them again. The last to leave ends them, and the next round starts
/// from nothing.
///
/// A rehearsal, not a test: it needs a database server, which
/// `just rehearse table` starts and names in `XLARGE_REHEARSAL_DB`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a rehearsal: just rehearse table"]
async fn thirty_follow_at_once_over_two_doors() {
    const GUESTS: usize = 30;
    const ROUNDS: usize = 5;
    let endpoint = std::env::var("XLARGE_REHEARSAL_DB").expect("XLARGE_REHEARSAL_DB");
    let credentials = || {
        Some(xlarge_platform::db::Credentials {
            username: std::env::var("XLARGE_DB_USER").expect("XLARGE_DB_USER"),
            password: std::env::var("XLARGE_DB_PASS").expect("XLARGE_DB_PASS"),
            level: xlarge_platform::db::Level::Root,
        })
    };
    let one = Db::connect_as(&endpoint, "followers", credentials())
        .await
        .expect("the first door's database");
    let two = Db::connect_as(&endpoint, "followers", credentials())
        .await
        .expect("the second door's database");
    let shop = std::sync::Arc::new(a_shop_on(one, xlarge_door::Limits::default()).await);
    let doors = [shop.router.clone(), another_door(&shop, two)];
    let mut passes = Vec::new();
    for _ in 0..GUESTS {
        passes.push(shop.pass("t4", "4444").await);
    }

    for round in 0..ROUNDS {
        let mut opening = Vec::new();
        for (n, pass) in passes.iter().enumerate() {
            let door = doors[n % 2].clone();
            let pass = pass.clone();
            opening.push(tokio::spawn(async move {
                let response = door
                    .oneshot(
                        Request::builder()
                            .uri("/api/v1/follow?record=tab:t4&read=shop.tab_mine")
                            .header("authorization", format!("Bearer {pass}"))
                            .body(Body::empty())
                            .expect("a request"),
                    )
                    .await
                    .expect("an answer");
                (response.status().as_u16(), response.into_body())
            }));
        }
        let mut statuses = std::collections::BTreeMap::new();
        let mut held = Vec::new();
        for one in opening {
            let (status, body) = one.await.expect("a guest");
            *statuses.entry(status).or_insert(0usize) += 1;
            held.push(body);
        }
        println!("round {round}: {statuses:?}");
        assert_eq!(
            statuses,
            std::collections::BTreeMap::from([(200u16, GUESTS)]),
            "round {round}: every guest is let in, none told of a conflict"
        );
        assert_eq!(
            lives_on(&shop.handle, "tab_line").await,
            2,
            "round {round}: one live query on the lines per door"
        );
        drop(held);
        let until = tokio::time::Instant::now() + xlarge_platform::db::TEST_BUDGET;
        // bounded: every turn waits for `until` at most, and past it the loop breaks.
        loop {
            let left = lives_on(&shop.handle, "tab_line").await;
            if left == 0 || tokio::time::Instant::now() > until {
                assert_eq!(left, 0, "round {round}: the last to leave ends them");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    println!(
        "{GUESTS} guests started following one table at once over two doors, {ROUNDS} rounds, every one let in"
    );
}

/// A person narrowed away from a module while they follow one of its records
/// (spec 037): the stream ends at its next pulse, their session goes on, and
/// following it again, or reading it, is refused as closed to this person.
#[tokio::test]
async fn a_follower_narrowed_away_from_the_module_is_let_go() {
    let shop = a_shop().await;
    let staff = shop.token("staff@example.com").await;
    let response = shop.follow(Some(&staff), None, "tab:t4", "shop.tab").await;
    assert_eq!(response.status().as_u16(), 200);
    let mut four = response.into_body().into_data_stream();
    assert!(!ends_within(&mut four, std::time::Duration::from_millis(300)).await);

    // Straight to the platform: the shop has one module, and a list that
    // leaves it out is what an owner's narrowing to another would write.
    identity::set_modules(&shop.handle, "staff@example.com", Some(vec!["till".into()]))
        .await
        .expect("narrowed");
    assert!(
        ends_within(&mut four, xlarge_platform::db::TEST_BUDGET).await,
        "the person's modules changed, so the stream ends"
    );
    let response = shop.follow(Some(&staff), None, "tab:t4", "shop.tab").await;
    assert_eq!(response.status().as_u16(), 403);
    let (status, refused) = shop
        .action(&staff, "shop.tab", serde_json::json!({ "id": "t4" }))
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "entitlement.not_for_this_person");
    // The session itself was not ended: the platform's own screens still answer.
    let (status, _) = shop
        .action(&staff, "notify.list", serde_json::json!({}))
        .await;
    assert_eq!(status, 200);
}

/// A request as it arrives over a connection from this address and port.
fn from(mut request: Request<Body>, at: &str) -> Request<Body> {
    request.extensions_mut().insert(axum::extract::ConnectInfo(
        at.parse::<std::net::SocketAddr>().expect("an address"),
    ));
    request
}

/// The acts told from one port, in the order they came.
fn told_from(port: u16) -> Vec<(xlarge_door::Traffic, bool)> {
    TRAFFIC
        .lock()
        .expect("the record")
        .iter()
        .filter(|(act, _)| act.client.port == Some(port))
        .cloned()
        .collect()
}

/// The product is told every write that went through and every door action
/// that was answered, with who, from which address and port, and when — and
/// nothing of a read, of a refusal or of what was sent (Yerly's spec 029).
#[tokio::test]
async fn the_product_is_told_each_act_with_the_callers_address_and_port() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let account = identity::get_user(&shop.handle, "owner@example.com")
        .await
        .expect("the owner")
        .id;
    let post = |token: Option<&str>, action: &str, context: serde_json::Value| {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/v1/action")
            .header("content-type", "application/json");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        request
            .body(Body::from(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context })
                    .to_string(),
            ))
            .expect("a request")
    };

    // A write with a session.
    let (status, closed) = shop
        .json(from(
            post(
                Some(&owner),
                "shop.counter_close",
                serde_json::json!({ "id": "t5" }),
            ),
            "203.0.113.9:51001",
        ))
        .await;
    assert_eq!(status, 200, "{closed}");
    let told = told_from(51001);
    assert_eq!(told.len(), 1, "{told:?}");
    let (act, answered) = &told[0];
    assert_eq!(act.action, "shop.counter_close");
    assert_eq!(act.account.as_deref(), Some(account.as_str()));
    assert!(act.session.is_some(), "the session it was made in");
    assert_eq!(act.client.address, "203.0.113.9");
    assert_eq!(act.tenant, shop.tenant);
    assert!(!answered, "a write's answer is not handed over");

    // A read, and a write refused: nothing.
    let (status, _) = shop
        .json(from(
            post(None, "shop.hours", serde_json::json!({})),
            "203.0.113.9:51002",
        ))
        .await;
    assert_eq!(status, 200);
    let (status, _) = shop
        .json(from(
            post(
                Some("not-a-session"),
                "shop.counter_close",
                serde_json::json!({ "id": "t5" }),
            ),
            "203.0.113.9:51003",
        ))
        .await;
    assert_ne!(status, 200);
    assert!(told_from(51002).is_empty() && told_from(51003).is_empty());

    // A door action, answered: told with its answer, which says what it opened.
    let (status, joined) = shop
        .json(from(
            post(
                None,
                "shop.join",
                serde_json::json!({ "tab": "t4", "code": "4444" }),
            ),
            "198.51.100.4:51004",
        ))
        .await;
    assert_eq!(status, 200, "{joined}");
    let told = told_from(51004);
    assert_eq!(told.len(), 1, "{told:?}");
    let (act, answered) = &told[0];
    assert_eq!(act.action, "shop.join");
    assert_eq!(act.account, None);
    assert_eq!(act.client.address, "198.51.100.4");
    assert!(answered);
}

/// A product with no modules of its own puts a takeout back through the door
/// (spec 080), as the console does: the workspace opens, its people sign in,
/// the chain says it was restored, and an app sealed under another server's
/// key is taken away, so its person sets one up again rather than meeting a
/// key nobody here can open.
#[tokio::test]
async fn a_product_puts_a_takeout_back() {
    let shop = a_shop().await;
    let owner = identity::get_user(&shop.handle, "owner@example.com")
        .await
        .expect("the owner");
    shop.handle
        .conn()
        .query(
            "CREATE authenticator SET user = type::record('app_user', $user),
                 sealed = 'sealed elsewhere', key_id = '0000000000000000',
                 confirmed_at = time::now()",
        )
        .bind(("user", owner.id.clone()))
        .await
        .expect("an app from elsewhere")
        .check()
        .expect("an app from elsewhere");
    let takeout = tenant::export(&shop.db, &shop.store, "corner")
        .await
        .expect("a takeout");

    SCHEMA_SCANS.set(0);
    let (restored, not_granted) = xlarge_door::restore::restore_from(
        &Shop,
        &shop.db,
        &shop.store,
        "corner_back",
        "The corner shop, back",
        || Ok(std::io::Cursor::new(takeout.as_bytes())),
        "a test",
    )
    .await
    .expect("put back");
    assert_eq!(SCHEMA_SCANS.get(), 1, "restore needs one catalog cleanup");
    assert_eq!(restored.state, tenant::State::Active.to_string());
    assert!(not_granted.is_empty(), "{not_granted:?}");

    let handle = shop
        .db
        .tenant(&restored.id().expect("an id"))
        .await
        .expect("a handle");
    assert!(
        !xlarge_platform::second_step::has_app(&handle, &owner.id)
            .await
            .expect("read"),
        "an app nobody here can open is gone"
    );
    let held = identity::sign_in_for_a_second_step(
        &handle,
        "owner@example.com",
        identity::Credential::Password("a long enough password"),
    )
    .await
    .0
    .expect("the owner signs in");
    assert_eq!(held.next, xlarge_platform::second_step::SET_UP);
    let mut noted = handle
        .conn()
        .query("SELECT VALUE action FROM audit WHERE action = 'tenant.import'")
        .await
        .expect("the chain");
    let noted: Vec<String> = noted.take(0).expect("entries");
    assert_eq!(noted.len(), 1, "{noted:?}");
}

/// A takeout's rows are put back without the field checks, so an account
/// this build would refuse must keep the whole workspace closed, even when
/// the other accounts could sign in.
#[tokio::test]
async fn a_takeout_with_an_invalid_email_stays_suspended() {
    let shop = a_shop().await;
    let takeout = tenant::export(&shop.db, &shop.store, "corner")
        .await
        .expect("a takeout");
    let bad = takeout.replace("staff@example.com", "invalid-address");
    assert_ne!(bad, takeout);
    let refused = xlarge_door::restore::restore_from(
        &Shop,
        &shop.db,
        &shop.store,
        "corner_bad",
        "The corner shop, broken",
        || Ok(std::io::Cursor::new(bad.as_bytes())),
        "a test",
    )
    .await
    .expect_err("the bad address must stop the restore");
    assert_eq!(refused.code, "db.invalid_value", "{refused:?}");
    assert_eq!(refused.field.as_deref(), Some("email"), "{refused:?}");
    let workspace = tenant::get(&shop.db, "corner_bad").await.expect("created");
    assert_eq!(workspace.state, tenant::State::Suspended.to_string());
}

/// A picker filled by the screen's read about its record is told what that
/// read was asked with, so what somebody types asks about the same record
/// (Yerly's ask of 2026-10-12; a table has been told since spec 008).
#[tokio::test]
async fn a_picker_filled_by_a_read_searches_about_the_same_record() {
    let shop = a_shop().await;
    let owner = shop.token("owner@example.com").await;
    let (status, messages) = shop
        .action(
            &owner,
            "screen:shop.pick-a-line",
            serde_json::json!({ "id": "t4" }),
        )
        .await;
    assert_eq!(status, 200, "{messages}");
    let picker = messages
        .as_array()
        .expect("messages")
        .iter()
        .flat_map(|message| {
            message["updateComponents"]["components"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .find(|component| component["id"] == "line")
        .expect("the picker");
    assert_eq!(
        picker["searchInput"],
        serde_json::json!({ "id": "t4" }),
        "{picker}"
    );
}
