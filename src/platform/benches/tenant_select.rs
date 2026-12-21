//! How much does it cost to answer for one tenant among many?
//!
//! Isolation by database is the decision the whole design rests on (ADR 0007),
//! and its price is paid on every single request: before anything happens, the
//! server has to be pointed at the right tenant's database. If that is slow,
//! the design is wrong, and it is better to know in week three than in month
//! nine.
//!
//! WHAT THIS MEASURES, AND WHAT IT DOES NOT. This runs against `mem://`, where
//! the datastore is in the process. It therefore measures the cost of the
//! selection itself, with no socket in the way, and answers one question only:
//! does pointing at a tenant cost anything worth caring about? It does not
//! measure a request end to end, because production speaks to SurrealDB over a
//! socket and that round trip dominates. The socket measurement belongs to
//! phase 1, when there is a server to point at.
//!
//! The gate: under 5 ms at the 95th percentile with fifty tenant databases
//! open. Above that, connection caching moves into the platform core in phase 1.
//!
//! Run with: cargo bench -p xlarge-platform

use std::time::Instant;

use xlarge_platform::db::{Db, TenantId};

#[tokio::main]
async fn main() {
    let tenants: Vec<TenantId> = (0..50)
        .map(|index| TenantId::parse(format!("t{index:03}")).expect("valid id"))
        .collect();

    let db = Db::in_memory().await.expect("a database");

    // Give every tenant a table, so the measurement covers a real database
    // rather than an empty name.
    for tenant in &tenants {
        let handle = db.tenant(tenant).await.expect("a handle");
        handle
            .conn()
            .query("DEFINE TABLE partner SCHEMALESS; CREATE partner SET name = 'seed'")
            .await
            .expect("schema")
            .check()
            .expect("applied");
    }

    // Warm up, then measure one selection plus one trivial read, which is what
    // the thinnest possible request does.
    for round in 0..2 {
        let mut samples = Vec::with_capacity(1000);
        for index in 0..1000 {
            let tenant = &tenants[index % tenants.len()];
            let started = Instant::now();
            let handle = db.tenant(tenant).await.expect("a handle");
            let _: Vec<serde_json::Value> = handle
                .conn()
                .query("SELECT * FROM partner ORDER BY id LIMIT 1")
                .await
                .expect("query")
                .take(0)
                .expect("rows");
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        if round == 0 {
            continue; // the first pass warms caches; it is not the measurement
        }
        samples.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
        let at = |q: f64| samples[((samples.len() as f64 - 1.0) * q) as usize];
        println!(
            "tenant selection over {} tenants, 1000 requests (mem:// — no socket)",
            tenants.len()
        );
        println!("  p50  {:.3} ms", at(0.50));
        println!("  p95  {:.3} ms", at(0.95));
        println!("  p99  {:.3} ms", at(0.99));
        println!("  max  {:.3} ms", samples[samples.len() - 1]);
        let verdict = if at(0.95) < 5.0 { "PASSES" } else { "FAILS" };
        println!("  gate {verdict}: p95 must stay under 5 ms");
    }
}
