//! What a request pays before and around its own work, over a socket, against
//! a real database.
//!
//! Phase 0's benchmark (`tenant_select`) ran against `mem://` and said so: it
//! measured pointing at a workspace with no socket in the way, and left the
//! socket measurement to a phase that had a server to point at. This is that
//! measurement, and spec 003 asks for three numbers:
//!
//! - **choosing a workspace**, with fifty of them open — the price the
//!   database-per-workspace decision charges on every single request;
//! - **a page of a hundred rows**, through `page::read`, the read every list
//!   screen makes;
//! - **one write through the door** with `Registry::call`: permission,
//!   entitlement, hooks (none are declared here), the write, and the audit
//!   chain's own serialised append.
//!
//! WHAT IT DOES NOT MEASURE. There is no HTTP in here, no JSON over the wire to
//! a browser, and no module's real work: the action it calls writes one row of
//! one table, so what is left is the platform's own cost. The door with a real
//! module behind it is `just rehearse how-heavy`, which times
//! `partners.create` through HTTP.
//!
//! Run it with `just bench`, which starts a database of its own, or point it at
//! one:
//!
//! ```text
//! XLARGE_BENCH_DB=ws://127.0.0.1:8000 XLARGE_BENCH_USER=root \
//!   XLARGE_BENCH_PASS=… cargo bench -p xlarge-platform --bench over_a_socket
//! ```
//!
//! With no `XLARGE_BENCH_DB` it runs in memory and says so on every line, so
//! that a number from a laptop's `cargo bench` is never mistaken for the
//! socket one.

use std::time::Instant;

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Credentials, Db, Handle, Level, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::{self, Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{entitlement, wire};

/// How many workspaces are open while one of them is answered for. Fifty is
/// what the phase-0 benchmark used, so the two numbers can be read side by side.
const WORKSPACES: usize = 50;
/// Rows in the table a page is read from.
const ROWS: usize = 1_000;
/// How many times each measurement is taken.
const SELECTIONS: usize = 1_000;
const PAGES: usize = 200;
const ACTIONS: usize = 200;

const BENCH_SCHEMA: &str = "
    DEFINE TABLE OVERWRITE bench_row SCHEMAFULL;
    DEFINE FIELD OVERWRITE name ON bench_row TYPE string;
    DEFINE FIELD OVERWRITE created_at ON bench_row TYPE datetime DEFAULT time::now();
    DEFINE FIELD OVERWRITE created_by ON bench_row TYPE option<record<app_user>>;
";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewRow {
    name: String,
}

fn add_row(ctx: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        let new: NewRow = wire::read(input)?;
        let mut answer = ctx
            .handle()
            .conn()
            .query(
                "CREATE bench_row SET name = $name,
                     created_by = type::record('app_user', $by)
                 RETURN record::id(id) AS id",
            )
            .bind(("name", new.name))
            .bind(("by", ctx.principal().user.clone()))
            .await
            .map_err(AppError::from)?;
        let made: Option<serde_json::Value> = answer.take(0).map_err(AppError::from)?;
        made.ok_or_else(|| AppError::internal("bench.not_made"))
    })
}

fn bench_actions() -> Vec<ActionDef> {
    vec![ActionDef {
        name: "bench.add",
        permission: "bench.admin",
        kind: ActionKind::Write,
        confirm: false,
        script_safe: false,
        summary: "Write one row, for a benchmark",
        personal: &[],
        handler: add_row,
    }]
}

#[derive(Debug, Clone, SurrealValue, serde::Serialize, serde::Deserialize)]
struct Row {
    id: String,
    name: String,
}

/// The samples of one measurement, read as a person reads them.
struct Timings {
    what: &'static str,
    samples: Vec<f64>,
}

impl Timings {
    fn at(&self, quantile: f64) -> f64 {
        self.samples[((self.samples.len() as f64 - 1.0) * quantile) as usize]
    }

    fn print(mut self) {
        self.samples
            .sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
        println!(
            "  {:<28} p50 {:>8.3} ms   p95 {:>8.3} ms   p99 {:>8.3} ms   max {:>8.3} ms   ({} taken)",
            self.what,
            self.at(0.50),
            self.at(0.95),
            self.at(0.99),
            self.samples[self.samples.len() - 1],
            self.samples.len(),
        );
    }
}

async fn timed<F, T>(what: &'static str, times: usize, mut one: F) -> Timings
where
    F: AsyncFnMut() -> T,
{
    // A warm-up pass that is not measured: the first call of each kind pays for
    // a connection, a prepared statement and a cold page cache.
    for _ in 0..(times / 10).max(1) {
        one().await;
    }
    let mut samples = Vec::with_capacity(times);
    for _ in 0..times {
        let started = Instant::now();
        one().await;
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    Timings { what, samples }
}

async fn workspace(db: &Db, key: &str) -> Result<TenantId> {
    let record = tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    record.id()
}

async fn seeded(handle: &Handle, rows: usize) -> Result<()> {
    handle
        .conn()
        .query(BENCH_SCHEMA)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    // In batches of a hundred, so one statement does not carry a thousand
    // objects — and a batch of exactly what was asked for, because a workspace
    // said to hold one row and holding a hundred is a different measurement.
    let mut written = 0;
    while written < rows {
        let batch = rows.min(written + 100);
        handle
            .conn()
            .query(
                "INSERT INTO bench_row array::map(array::range($from, $to),
                     |$n| { name: 'Row ' + <string>$n })",
            )
            .bind(("from", written))
            .bind(("to", batch))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        written = batch;
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let endpoint = std::env::var("XLARGE_BENCH_DB").ok();
    let namespace = std::env::var("XLARGE_BENCH_NS").unwrap_or_else(|_| "bench".into());
    let credentials = match (
        std::env::var("XLARGE_BENCH_USER").ok(),
        std::env::var("XLARGE_BENCH_PASS").ok(),
    ) {
        (Some(username), Some(password)) => Some(Credentials {
            username,
            password,
            level: match std::env::var("XLARGE_BENCH_LEVEL").as_deref() {
                Ok("namespace" | "ns") => Level::Namespace,
                _ => Level::Root,
            },
        }),
        _ => None,
    };
    let (db, where_it_ran) = match &endpoint {
        Some(endpoint) => (
            Db::connect_as(endpoint.clone(), namespace, credentials)
                .await
                .expect("the database this benchmark was pointed at"),
            format!("over a socket, {endpoint}"),
        ),
        None => (
            Db::in_memory().await.expect("an in-memory database"),
            "mem:// — NOT the socket measurement; pass XLARGE_BENCH_DB".to_string(),
        ),
    };

    // Fifty workspaces, so that choosing one is chosen from many.
    let mut keys = Vec::with_capacity(WORKSPACES);
    for index in 0..WORKSPACES {
        let key = format!("bench{index:03}");
        let id = workspace(&db, &key).await.expect("a workspace");
        if index > 0 {
            // The rest hold one row each: enough to be a real database.
            let handle = db.tenant(&id).await.expect("a handle");
            seeded(&handle, 1).await.expect("a row");
        }
        keys.push(id);
    }

    // The first one is the busy one: people, a module, and a table to page.
    let busy = keys[0].clone();
    let handle = db.tenant(&busy).await.expect("a handle");
    identity::migrate(&handle).await.expect("identity");
    seeded(&handle, ROWS).await.expect("rows");
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@bench.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("an owner");
    entitlement::grant(
        &db,
        busy.as_str(),
        "bench",
        Some("for a benchmark".into()),
        None,
    )
    .await
    .expect("the module");

    let store = Store::in_memory();
    let grant = identity::sign_in(&handle, "owner@bench.test", "a long enough password")
        .await
        .expect("a sign-in");
    let ctx = Ctx::open(&db, &store, busy.as_str(), &grant.token)
        .await
        .expect("a context");
    let mut registry = Registry::new();
    registry
        .add(xlarge_platform::actions::definitions())
        .expect("the platform's own");
    registry.add(bench_actions()).expect("the bench module");

    println!("\nWhat a request pays, {WORKSPACES} workspaces open ({where_it_ran})");

    let choosing = timed("choosing a workspace", SELECTIONS, async || {
        let at = fastrand_index(SELECTIONS);
        let handle = db.tenant(&keys[at % keys.len()]).await.expect("a handle");
        let _: Vec<serde_json::Value> = handle
            .conn()
            .query("SELECT name FROM bench_row ORDER BY id LIMIT 1")
            .await
            .expect("a read")
            .take(0)
            .expect("rows");
    })
    .await;
    choosing.print();

    let paging = timed("a page of 100 rows", PAGES, async || {
        let _: Listing<Row> = page::read(
            &handle,
            Source {
                table: "bench_row",
                fields: "record::id(id) AS id, name",
                order_by: "name",
                sort_key: SortKey::Text,
                newest_first: false,
                filter: &[],
            },
            &Page {
                limit: Some(100),
                ..Page::default()
            },
            vec![],
            |row: &Row| Cursor::at(row.name.clone(), row.id.clone()),
        )
        .await
        .expect("a page");
    })
    .await;
    paging.print();

    // Named for what it is. Everything a request pays inside the platform —
    // the permission, the entitlement, the hooks (this module declares none),
    // the write, and the audit chain's own serialised append — and nothing
    // that a browser pays: no HTTP, no token, no JSON over a wire, and a
    // handler that writes one row of one table. The door with a real module
    // behind it is `just rehearse how-heavy`.
    let acting = timed("one write through the door", ACTIONS, async || {
        registry
            .call(&ctx, "bench.add", serde_json::json!({ "name": "One row" }))
            .await
            .expect("the action");
    })
    .await;
    acting.print();

    if endpoint.is_none() {
        println!(
            "\n  These are in-memory numbers. The measurement spec 003 asks for is the socket one:\n  just bench"
        );
    }
}

/// A different workspace each time, without a random number generator: the
/// benchmark walks the list, which is what a server with many workspaces open
/// does over a minute anyway.
fn fastrand_index(_: usize) -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
