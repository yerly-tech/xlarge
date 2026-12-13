//! Idiom 11: a reference that must exist, and must be this workspace's.
//!
//! Seven rules in phase 2's list are the same sentence with different nouns: a
//! movement names a product, a result names a sample, a line names an account,
//! and the thing named has to be there. In PostgreSQL that sentence was one
//! word — `REFERENCES` — and the database did the rest.
//!
//! SurrealDB has no foreign key, and the type that looks like one is not one:
//!
//! ```surql
//! DEFINE FIELD product ON stock_move TYPE record<product>;
//! ```
//!
//! `record<product>` checks the *table name* and nothing else. It is
//! `TEXT CHECK (value LIKE 'product:%')`, not a foreign key:
//! `CREATE stock_move SET product = product:ghost` is accepted and the row is
//! written, pointing at nothing. The first test asserts that, because the
//! danger is the reason for everything after it.
//!
//! What does check is an ASSERT, and `record::exists()` is in 3.2.4:
//!
//! ```surql
//! DEFINE FIELD product ON stock_move TYPE record<product>
//!     ASSERT record::exists($value);
//! ```
//!
//! That closes the write side. The delete side is a separate question with a
//! separate answer, and 3.2.4 turns out to have two:
//!
//! * `REFERENCE ON DELETE REJECT` on the referring field, which the storage
//!   layer enforces — it parses, it works, and it needs no experimental flag.
//!   Its refusal is prose, so a module cannot translate it into a message.
//! * a `DEFINE EVENT ... WHEN $event = "DELETE"` that looks for referring rows
//!   and throws the module's own code. Slower, and translatable.
//!
//! `TYPE references<stock_move>` — the back-reference field — does **not**
//! parse in this build ("Unexpected token `REFERENCES`, expected a kind name"),
//! so only the referring half of record references is available here.
//!
//! And then there is the part neither of them covers. Measured on the memory
//! engine and again on a real `surrealkv://` server: while one transaction sits
//! between its existence check and its write, a delete committed by another
//! session slips underneath both mechanisms, and the move lands pointing at a
//! product that is gone — 40 rounds of 40 in memory, 20 of 20 on the server.
//! The fix is not another read. It is a *write* to the referenced row inside
//! the same transaction, so the two transactions collide on a key and one of
//! them is thrown out. The third test is that, run both ways round, and it
//! measures the unanchored form beside it so the anchor is visibly the thing
//! doing the work.

use std::sync::Arc;

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;

async fn tenant(db: &Db, name: &str) -> Result<Handle> {
    db.tenant(&TenantId::parse(name)?).await
}

/// Moves whose product is not there any more, counted by walking the table.
///
/// This is the question the whole idiom exists to keep answering "none".
async fn dangling(t: &Handle) -> Result<Vec<String>> {
    let rows: Vec<serde_json::Value> = t
        .conn()
        .query("SELECT meta::id(id) AS name FROM stock_move WHERE !record::exists(product)")
        .await?
        .take(0)?;
    Ok(rows
        .iter()
        .map(|row| row["name"].as_str().unwrap_or_default().to_string())
        .collect())
}

async fn move_count(t: &Handle) -> Result<usize> {
    let rows: Vec<serde_json::Value> =
        t.conn().query("SELECT id FROM stock_move").await?.take(0)?;
    Ok(rows.len())
}

/// 11. A reference is checked by an ASSERT or it is not checked at all.
///
/// Four things are asserted here and the first is the uncomfortable one: with
/// only `TYPE record<product>`, a move pointing at a product that has never
/// existed is *accepted*. If that ever stops being true this test fails, and
/// the failure is good news — but until then the ASSERT below is not belt and
/// braces, it is the only thing between the ledger and a row that refers to
/// nothing.
#[tokio::test]
async fn a_row_pointing_at_something_that_is_not_there_is_refused() -> Result<()> {
    let db = Db::in_memory().await?;

    // --- The danger. `record<product>` alone. ---
    let loose = tenant(&db, "loose").await?;
    loose
        .conn()
        .query(
            "DEFINE TABLE product SCHEMAFULL;
             DEFINE FIELD name ON product TYPE string;
             DEFINE TABLE partner SCHEMAFULL;
             DEFINE FIELD name ON partner TYPE string;
             DEFINE TABLE stock_move SCHEMAFULL;
             DEFINE FIELD product ON stock_move TYPE record<product>;
             DEFINE FIELD qty ON stock_move TYPE number;
             CREATE product:real SET name = 'Real';
             CREATE partner:acme SET name = 'Acme';",
        )
        .await?
        .check()?;

    loose
        .conn()
        .query("CREATE stock_move:bad SET product = product:ghost, qty = 1")
        .await?
        .check()
        .expect("`record<product>` does NOT check existence: this write is accepted");
    assert_eq!(
        dangling(&loose).await?,
        ["bad"],
        "and the row really is there, pointing at a product that never existed"
    );

    // What the type *does* do, which is why it is still worth writing: the
    // table name is checked, so another table's record and a bare string are
    // both refused. That is a real check; it is just not the one anybody wants.
    assert!(
        loose
            .conn()
            .query("CREATE stock_move:wrong SET product = partner:acme, qty = 1")
            .await?
            .check()
            .is_err(),
        "a record of another table is refused by the type"
    );
    assert!(
        loose
            .conn()
            .query("CREATE stock_move:text SET product = 'product:real', qty = 1")
            .await?
            .check()
            .is_err(),
        "a bare string is refused by the type"
    );

    // --- The rule. Same schema, one ASSERT added. ---
    let strict = tenant(&db, "strict").await?;
    strict
        .conn()
        .query(
            "DEFINE TABLE product SCHEMAFULL;
             DEFINE FIELD name ON product TYPE string;
             DEFINE TABLE partner SCHEMAFULL;
             DEFINE FIELD name ON partner TYPE string;
             DEFINE TABLE stock_move SCHEMAFULL;
             DEFINE FIELD product ON stock_move TYPE record<product>
                 ASSERT record::exists($value);
             DEFINE FIELD qty ON stock_move TYPE number;
             CREATE product:real SET name = 'Real';
             CREATE partner:acme SET name = 'Acme';",
        )
        .await?
        .check()?;

    let ghost = strict
        .conn()
        .query("CREATE stock_move:bad SET product = product:ghost, qty = 1")
        .await?
        .check();
    let err: xlarge_platform::AppError = ghost
        .expect_err("a move pointing at a product that is not there must be refused")
        .into();
    assert_eq!(err.code, "db.invalid_value");
    assert_eq!(
        err.field.as_deref(),
        Some("product"),
        "the refusal must name the field, so a module can put a mark next to it"
    );

    // Another table's record is still refused, now by the type rather than the
    // ASSERT — `partner:acme` exists, so `record::exists` alone would have let
    // it through. Both halves are needed: the type says which table, the ASSERT
    // says that the row is there.
    assert!(
        strict
            .conn()
            .query("CREATE stock_move:wrong SET product = partner:acme, qty = 1")
            .await?
            .check()
            .is_err(),
        "a partner is not a product, however real it is"
    );
    assert!(
        strict
            .conn()
            .query("CREATE stock_move:text SET product = 'product:real', qty = 1")
            .await?
            .check()
            .is_err(),
        "a bare string is still refused"
    );

    // A good reference is accepted, or the rule would be refusing everything
    // and scoring full marks for it.
    strict
        .conn()
        .query("CREATE stock_move:good SET product = product:real, qty = 1")
        .await?
        .check()
        .expect("a move pointing at a real product must be accepted");
    assert_eq!(
        move_count(&strict).await?,
        1,
        "exactly the good move landed"
    );
    assert!(
        dangling(&strict).await?.is_empty(),
        "and nothing in the table points at a missing product"
    );

    // The rule holds on the way in and on the way past: an UPDATE that moves a
    // good reference onto a ghost is refused too. A field ASSERT runs on every
    // write, which a CHECK constraint did as well and a hand-written service
    // check usually does not.
    assert!(
        strict
            .conn()
            .query("UPDATE stock_move:good SET product = product:ghost")
            .await?
            .check()
            .is_err(),
        "a move must not be edited onto a product that is not there"
    );
    assert!(
        dangling(&strict).await?.is_empty(),
        "the refused update leaves the good reference where it was"
    );
    Ok(())
}

/// 11b. The other side of the same rule: what happens to the move when the
/// product it names is deleted.
///
/// The ASSERT above runs when a `stock_move` is written. Nothing runs when a
/// `product` is deleted, so on its own the ASSERT holds the front door and
/// leaves the back one open. This test measures all three states: no guard, the
/// built-in `REFERENCE ON DELETE REJECT`, and an event that throws the module's
/// own code — and `ON DELETE CASCADE`, which parses and is the wrong answer for
/// a ledger, so it is stated here rather than discovered later.
#[tokio::test]
async fn deleting_a_product_a_move_points_at() -> Result<()> {
    let db = Db::in_memory().await?;

    // --- No guard. The ASSERT does not survive the delete. ---
    let open = tenant(&db, "open").await?;
    open.conn()
        .query(
            "DEFINE TABLE product SCHEMAFULL;
             DEFINE FIELD name ON product TYPE string;
             DEFINE TABLE stock_move SCHEMAFULL;
             DEFINE FIELD product ON stock_move TYPE record<product>
                 ASSERT record::exists($value);
             DEFINE FIELD qty ON stock_move TYPE number;
             CREATE product:p1 SET name = 'Real';
             CREATE stock_move:m1 SET product = product:p1, qty = 1;",
        )
        .await?
        .check()?;
    open.conn()
        .query("DELETE product:p1")
        .await?
        .check()
        .expect("nothing stops the delete: the ASSERT only guards writes to stock_move");
    assert_eq!(
        dangling(&open).await?,
        ["m1"],
        "so the move is left pointing at a product that is gone"
    );
    // The row is still readable, which is what makes this quiet: the reference
    // resolves to NONE rather than failing, so a report simply loses a name.
    let row: Vec<serde_json::Value> = open
        .conn()
        .query("SELECT product.name AS name FROM stock_move:m1")
        .await?
        .take(0)?;
    assert!(
        row[0]["name"].is_null(),
        "a dangling reference reads as nothing at all, it does not raise"
    );

    // --- REFERENCE ON DELETE REJECT. The built-in, and it is really built in. ---
    let rejecting = tenant(&db, "rejecting").await?;
    rejecting
        .conn()
        .query(
            "DEFINE TABLE product SCHEMAFULL;
             DEFINE FIELD name ON product TYPE string;
             DEFINE TABLE stock_move SCHEMAFULL;
             DEFINE FIELD product ON stock_move TYPE record<product>
                 ASSERT record::exists($value)
                 REFERENCE ON DELETE REJECT;
             DEFINE FIELD qty ON stock_move TYPE number;
             CREATE product:p1 SET name = 'Real';
             CREATE product:free SET name = 'Nobody wants me';
             CREATE stock_move:m1 SET product = product:p1, qty = 1;",
        )
        .await?
        .check()?;
    let refused = rejecting
        .conn()
        .query("DELETE product:p1")
        .await?
        .check()
        .expect_err("a product a move points at must not be deletable");
    assert!(
        refused.to_string().contains("ON DELETE REJECT"),
        "the clause is what refused it, not something else: {refused}"
    );
    let left: Vec<serde_json::Value> = rejecting
        .conn()
        .query("SELECT meta::id(id) AS name FROM product ORDER BY name")
        .await?
        .take(0)?;
    assert_eq!(left.len(), 2, "the refused delete removed nothing");
    assert!(dangling(&rejecting).await?.is_empty());
    // And a product nobody points at is still free to go, or the rule would be
    // refusing every delete and passing this test for it.
    rejecting
        .conn()
        .query("DELETE product:free")
        .await?
        .check()
        .expect("an unreferenced product is deletable");

    // The clause does not replace the ASSERT. On its own it tracks references
    // that exist; it says nothing about one that never did.
    let clause_only = tenant(&db, "clause_only").await?;
    clause_only
        .conn()
        .query(
            "DEFINE TABLE product SCHEMAFULL;
             DEFINE FIELD name ON product TYPE string;
             DEFINE TABLE stock_move SCHEMAFULL;
             DEFINE FIELD product ON stock_move TYPE record<product>
                 REFERENCE ON DELETE REJECT;
             DEFINE FIELD qty ON stock_move TYPE number;",
        )
        .await?
        .check()?;
    clause_only
        .conn()
        .query("CREATE stock_move:bad SET product = product:ghost, qty = 1")
        .await?
        .check()
        .expect("REFERENCE without the ASSERT still admits a ghost");
    assert_eq!(
        dangling(&clause_only).await?,
        ["bad"],
        "so the two clauses answer different questions and a field needs both"
    );

    // --- ON DELETE CASCADE. It parses, it works, and it is the wrong answer
    // for an append-only ledger: the delete succeeds and takes the movements
    // with it. Written down here so the next module chooses it on purpose. ---
    let cascading = tenant(&db, "cascading").await?;
    cascading
        .conn()
        .query(
            "DEFINE TABLE product SCHEMAFULL;
             DEFINE FIELD name ON product TYPE string;
             DEFINE TABLE stock_move SCHEMAFULL;
             DEFINE FIELD product ON stock_move TYPE record<product>
                 ASSERT record::exists($value)
                 REFERENCE ON DELETE CASCADE;
             DEFINE FIELD qty ON stock_move TYPE number;
             CREATE product:p1 SET name = 'Real';
             CREATE stock_move:m1 SET product = product:p1, qty = 1;",
        )
        .await?
        .check()?;
    cascading
        .conn()
        .query("DELETE product:p1")
        .await?
        .check()
        .expect("CASCADE lets the delete through");
    assert_eq!(
        move_count(&cascading).await?,
        0,
        "and silently deletes the posted movement, which a ledger may not do"
    );

    // --- An event instead, for a rule that has to say something a person can
    // read. The refusal arrives as the module's own code; the REJECT clause's
    // does not. ---
    let evented = tenant(&db, "evented").await?;
    evented
        .conn()
        .query(
            r#"DEFINE TABLE product SCHEMAFULL;
               DEFINE FIELD name ON product TYPE string;
               DEFINE TABLE stock_move SCHEMAFULL;
               DEFINE FIELD product ON stock_move TYPE record<product>
                   ASSERT record::exists($value);
               DEFINE FIELD qty ON stock_move TYPE number;
               DEFINE INDEX stock_move_product ON stock_move FIELDS product;
               DEFINE EVENT product_still_used ON TABLE product WHEN $event = "DELETE"
                   THEN {
                       IF (SELECT VALUE id FROM stock_move WHERE product = $before.id ORDER BY id LIMIT 1)[0] {
                           THROW '{"code":"product.still_referenced","field":"product"}'
                       }
                   };
               CREATE product:p1 SET name = 'Real';
               CREATE product:free SET name = 'Nobody wants me';
               CREATE stock_move:m1 SET product = product:p1, qty = 1;"#,
        )
        .await?
        .check()?;
    let thrown: xlarge_platform::AppError = evented
        .conn()
        .query("DELETE product:p1")
        .await?
        .check()
        .expect_err("the event must refuse the delete")
        .into();
    assert_eq!(
        thrown.code, "product.still_referenced",
        "an event can name the rule; the REJECT clause answers in prose"
    );
    assert!(dangling(&evented).await?.is_empty());
    assert_eq!(
        move_count(&evented).await?,
        1,
        "the refused delete left the movement alone"
    );
    evented
        .conn()
        .query("DELETE product:free")
        .await?
        .check()
        .expect("an unreferenced product is still deletable");

    // --- The anchor's own trap, which cost a reader a test that passed for the
    // wrong reason. Every master table in this repository is SCHEMAFULL, so
    // touching the referenced row on a field nobody declared does not merely
    // fail to anchor anything: it fails the whole transaction, and the write
    // that was supposed to be protected never lands. A test that then checks
    // "no dangling row" is checking that nothing happened. ---
    let undeclared = tenant(&db, "undeclared").await?;
    undeclared
        .conn()
        .query(
            "DEFINE TABLE product SCHEMAFULL;
             DEFINE FIELD name ON product TYPE string;
             DEFINE TABLE stock_move SCHEMAFULL;
             DEFINE FIELD product ON stock_move TYPE record<product>
                 ASSERT record::exists($value);
             DEFINE FIELD qty ON stock_move TYPE number;
             CREATE product:p1 SET name = 'Real';",
        )
        .await?
        .check()?;
    let broken = undeclared
        .guarded(
            "UPDATE product:p1 SET touched = time::now();
             CREATE stock_move SET product = product:p1, qty = 1;",
        )
        .run()
        .await
        .map(|_| ())
        .expect_err("an undeclared field on a SCHEMAFULL table is refused");
    assert_eq!(broken.code, "db.unexpected");
    assert_eq!(
        move_count(&undeclared).await?,
        0,
        "and the movement the anchor was protecting never landed"
    );
    Ok(())
}

/// The schema the race is run against: the ASSERT for the write side, the
/// REJECT clause for the delete side, and `touched` declared so the anchor has
/// somewhere to land.
const RACED: &str = r#"
    DEFINE TABLE product SCHEMAFULL;
    DEFINE FIELD name ON product TYPE string;
    DEFINE FIELD touched ON product TYPE option<datetime>;
    DEFINE TABLE stock_move SCHEMAFULL;
    DEFINE FIELD product ON stock_move TYPE record<product>
        ASSERT record::exists($value)
        REFERENCE ON DELETE REJECT;
    DEFINE FIELD qty ON stock_move TYPE number;
"#;

/// What one round of the race saw.
struct Round {
    /// Moves left pointing at a product that is gone. Must always be 0.
    dangling: usize,
    /// The write was answered `Ok`.
    inserted: bool,
    /// The delete was answered `Ok`.
    deleted: bool,
    /// Movements in the table afterwards. Asked of the table rather than taken
    /// from `inserted`, because a caller answered `Ok` and a row on disk are not
    /// the same claim: a `DELETE` addressed through `type::record()` was seen
    /// answering `Ok` in about one round in a hundred having matched nothing.
    moves: usize,
    /// Whether the product is really gone afterwards, asked the same way.
    product_gone: bool,
}

/// One product, one task writing a move against it, one task deleting it,
/// released together.
///
/// `anchor` is the whole question: whether the writing transaction also *writes*
/// to the product it is about to name. `window` puts a moment between the check
/// and the write, inside the transaction — both settings are run, because for
/// one idiom the window is what makes the race appear and for another it is what
/// hides it. `deleter_waits` lets the writer get in first, so the delete has to
/// be the one refused; without it the shorter transaction wins every time and
/// only one of the two orders is ever tested.
async fn one_round(anchor: bool, window: bool, deleter_waits_ms: u64) -> Result<Round> {
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    t.conn().query(RACED).await?.check()?;
    t.conn()
        .query("CREATE product:p1 SET name = 'Real'")
        .await?
        .check()?;

    // Sessions are opened before the gate: opening one costs a round trip and
    // would stagger the start the gate exists to synchronise.
    let writer = t.own_session().await?;
    let deleter = t.own_session().await?;

    // The anchor. `time::now()` is only there to make it a write; what matters
    // is that the key is touched, so the delete and this transaction collide.
    let touch = if anchor {
        "UPDATE $product SET touched = time::now();"
    } else {
        ""
    };
    // The window is inside the transaction, so it really is a gap between the
    // check and the write rather than a gap between two queries.
    let pause = if window { "sleep 40ms;" } else { "" };
    let body = format!(
        "LET $product = type::record('product', $id);
         {touch}
         IF !record::exists($product) {{ THROW '{{\"code\":\"stock.no_such_product\"}}' }};
         {pause}
         CREATE stock_move SET product = $product, qty = 1;"
    );

    let gate = Arc::new(tokio::sync::Barrier::new(2));
    let writing = {
        let gate = gate.clone();
        tokio::spawn(async move {
            gate.wait().await;
            // One attempt only. A retry would paper over the collision this
            // test exists to provoke.
            writer
                .guarded(body)
                .bind("id", "p1")
                .attempts(1)
                .run()
                .await
        })
    };
    let deleting = {
        let gate = gate.clone();
        tokio::spawn(async move {
            gate.wait().await;
            if deleter_waits_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(deleter_waits_ms)).await;
            }
            deleter
                .guarded("DELETE type::record('product', $id);")
                .bind("id", "p1")
                .attempts(1)
                .run()
                .await
        })
    };
    let inserted = writing.await.expect("the writer panicked").is_ok();
    let deleted = deleting.await.expect("the deleter panicked").is_ok();

    let products: Vec<serde_json::Value> =
        t.conn().query("SELECT id FROM product").await?.take(0)?;
    Ok(Round {
        dangling: dangling(&t).await?.len(),
        inserted,
        deleted,
        moves: move_count(&t).await?,
        product_gone: products.is_empty(),
    })
}

/// The rule under a real race, which is the only test of it that counts.
///
/// One task writes a movement against a product while another deletes that
/// product, both on their own sessions, on a runtime with real threads,
/// released together by a barrier. Whatever the interleaving, the table may
/// never be left holding a movement that points at a product which is gone —
/// and at least one of the two must have succeeded, because a round where
/// everybody was refused would otherwise score full marks.
///
/// Four configurations, twenty rounds each, and then the same race with the
/// anchor taken out. The anchored counts were 0 in every configuration — 2,400
/// rounds here at twenty writers' worth of hammering, and 80 rounds against a
/// `surreal start --bind ... surrealkv://` server, which is a different storage
/// engine and a different process. The unanchored one leaves a dangling row in
/// every round of both. That contrast is the point: it is this test's own
/// mutation check, run every time rather than once by hand, and it is why the
/// body of a guarded write has to touch the row it is about to name.
///
/// The loser of an anchored round is refused with `db.unexpected`, not
/// `db.conflict`: the conflict is reported by SurrealDB against the `COMMIT`
/// statement while the statements before it say only "not executed", and
/// `Response::check` answers with the first of those. So `Guarded::attempts`
/// does not retry this shape. That is a platform matter rather than an idiom
/// one, and it is written here because this is where it shows.
///
/// If the unanchored assertion ever fails, do not delete it — SurrealDB will
/// have started detecting the conflict on its own, and the anchor can then be
/// reconsidered on purpose.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_move_and_a_delete_at_the_same_instant_cannot_leave_a_dangling_row() -> Result<()> {
    const ROUNDS: usize = 20;

    for window in [false, true] {
        for deleter_waits_ms in [0u64, 5] {
            let mut inserts = 0usize;
            let mut deletes = 0usize;
            for round in 0..ROUNDS {
                let o = one_round(true, window, deleter_waits_ms).await?;
                assert_eq!(
                    o.dangling, 0,
                    "round {round} (window={window}, deleter_waits={deleter_waits_ms}ms) \
                     left a movement pointing at a product that is gone"
                );
                assert!(
                    o.inserted || o.deleted,
                    "round {round} (window={window}, deleter_waits={deleter_waits_ms}ms) \
                     refused both callers, which is not a rule working"
                );
                // The stronger form of the same guard, asked of the table
                // rather than of the two answers. A rule that refused
                // everything would score full marks on the line above if one
                // of the refusals happened to be a success that committed
                // nothing, and that has been seen happening.
                assert!(
                    o.moves > 0 || o.product_gone,
                    "round {round} (window={window}, deleter_waits={deleter_waits_ms}ms) \
                     changed nothing at all: no movement was written and the product \
                     is still there"
                );
                inserts += usize::from(o.inserted);
                deletes += usize::from(o.deleted);
            }
            println!(
                "anchored window={window} deleter_waits={deleter_waits_ms}ms: \
                 dangling=0/{ROUNDS} move_won={inserts} delete_won={deletes}"
            );
        }
    }

    // The same race with the anchor removed, to show the anchor is what is
    // holding it. The writer sits between its check and its write while the
    // delete commits underneath it; neither the ASSERT nor the REJECT clause
    // sees a thing, because neither transaction ever touches a key the other
    // wrote.
    let mut unguarded = 0usize;
    for _ in 0..ROUNDS {
        let o = one_round(false, true, 5).await?;
        unguarded += usize::from(o.dangling > 0);
    }
    println!("unanchored window=true deleter_waits=5ms: dangling={unguarded}/{ROUNDS}");
    assert!(
        unguarded > 0,
        "the unanchored form left no dangling row in {ROUNDS} rounds — either the \
         race stopped being provoked, or SurrealDB now catches it by itself"
    );
    Ok(())
}
