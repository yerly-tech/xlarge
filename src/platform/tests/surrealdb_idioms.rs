//! The nine idioms phase 0 exists to settle.
//!
//! The previous system kept its rules inside PostgreSQL: 600 CHECK constraints,
//! 34 triggers, row-level security, a deferred trigger for the ledger. A
//! rewrite that moves those into Rust loses them quietly, because the new code
//! never attempts the write it no longer forbids (the private legacy gaps notes,
//! section 3.1). So before any module is written, each kind of rule gets an
//! expression in SurrealDB and a test that tries to break it.
//!
//! Every test opens its own database in memory. Nothing is installed, nothing
//! is shared, and a failure here means a design decision, not a flaky test.

use std::time::Instant;

use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::schema;
use xlarge_platform::test_support::deadline;

async fn tenant(db: &Db, name: &str) -> Result<xlarge_platform::db::Handle> {
    db.tenant(&TenantId::parse(name)?).await
}

/// 1. A tenant is a database. Data written for one tenant is not visible to
/// another, and there is no filter anywhere that could be forgotten.
///
/// Both tenants are created and migrated here on purpose. An earlier version of
/// this test left the second tenant empty, so it passed because the table was
/// missing rather than because anything was isolated: it would have gone on
/// passing with the boundary removed. A test that proves less than its name is
/// worse than no test, because it closes the question.
#[tokio::test]
async fn tenant_data_never_crosses_into_another_tenant() -> Result<()> {
    let db = Db::in_memory().await?;
    let schema = "DEFINE TABLE IF NOT EXISTS partner SCHEMALESS;";

    let a = tenant(&db, "acme").await?;
    a.conn().query(schema).await?.check()?;
    a.conn()
        .query("CREATE partner SET name = 'Acme'")
        .await?
        .check()?;

    // A real second tenant, with the same table and its own row.
    let b = tenant(&db, "globex").await?;
    b.conn().query(schema).await?.check()?;
    b.conn()
        .query("CREATE partner SET name = 'Globex'")
        .await?
        .check()?;

    let rows: Vec<serde_json::Value> = b.conn().query("SELECT name FROM partner").await?.take(0)?;
    assert_eq!(rows.len(), 1, "a tenant sees its own rows and no others");
    assert_eq!(rows[0]["name"], "Globex");

    // And the first tenant is untouched by the second having been opened.
    let a = tenant(&db, "acme").await?;
    let rows: Vec<serde_json::Value> = a.conn().query("SELECT name FROM partner").await?.take(0)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "Acme");
    Ok(())
}

/// 1b. A handle stays bound to the tenant it was opened for, even while another
/// tenant is being served.
///
/// This is the property the whole design rests on. It was the phase-0 gate: in
/// memory the platform shared one session, so a handle followed whichever
/// tenant was opened last. Phase 1 gives every database its own connection, and
/// this test is what says so.
#[tokio::test]
async fn a_handle_stays_bound_while_another_tenant_is_served() -> Result<()> {
    let db = Db::in_memory().await?;
    let schema = "DEFINE TABLE IF NOT EXISTS partner SCHEMALESS;";

    let a = tenant(&db, "acme").await?;
    a.conn().query(schema).await?.check()?;
    a.conn()
        .query("CREATE partner SET name = 'Acme'")
        .await?
        .check()?;

    let b = tenant(&db, "globex").await?;
    b.conn().query(schema).await?.check()?;
    b.conn()
        .query("CREATE partner SET name = 'Globex'")
        .await?
        .check()?;

    // `a` was opened before `b`. It must still answer for Acme.
    let rows: Vec<serde_json::Value> = a.conn().query("SELECT name FROM partner").await?.take(0)?;
    assert_eq!(
        rows[0]["name"], "Acme",
        "a handle must not follow another tenant"
    );
    Ok(())
}

/// 2. A field rule lives in the schema. ASSERT is what CHECK was.
#[tokio::test]
async fn a_field_rule_refuses_a_bad_value() -> Result<()> {
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    t.conn()
        .query(
            "DEFINE TABLE partner SCHEMAFULL;
             DEFINE FIELD name ON partner TYPE string
                 ASSERT string::len(string::trim($value)) > 0;",
        )
        .await?
        .check()?;

    t.conn()
        .query("CREATE partner SET name = 'Acme'")
        .await?
        .check()?;

    let refused = t
        .conn()
        .query("CREATE partner SET name = '   '")
        .await?
        .check();
    assert!(
        refused.is_err(),
        "a blank name must be refused by the database"
    );
    Ok(())
}

/// 3. An append-only table. This is what the stock and journal guards were.
#[tokio::test]
async fn an_append_only_table_refuses_updates_and_deletes() -> Result<()> {
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    t.conn()
        .query(
            r#"DEFINE TABLE stock_move SCHEMAFULL;
               DEFINE FIELD qty ON stock_move TYPE number;
               DEFINE EVENT stock_move_append_only ON TABLE stock_move
                   WHEN $event = "UPDATE" OR $event = "DELETE"
                   THEN { THROW '{"code":"stock.move_immutable"}' };"#,
        )
        .await?
        .check()?;

    t.conn()
        .query("CREATE stock_move:one SET qty = 5")
        .await?
        .check()?;

    let updated = t
        .conn()
        .query("UPDATE stock_move:one SET qty = 6")
        .await?
        .check();
    assert!(updated.is_err(), "a posted movement must not be editable");

    let deleted = t.conn().query("DELETE stock_move:one").await?.check();
    assert!(deleted.is_err(), "a posted movement must not be deletable");

    // The thrown payload is the error contract, so it needs no second mapping.
    let err: xlarge_platform::AppError = updated.unwrap_err().into();
    assert_eq!(err.code, "stock.move_immutable");
    Ok(())
}

/// 4. A rule that spans rows: debits equal credits, checked inside the
/// transaction that writes them, and the whole thing rolls back if not.
#[tokio::test]
async fn an_unbalanced_entry_is_rolled_back_whole() -> Result<()> {
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    t.conn()
        .query(
            "DEFINE TABLE journal_line SCHEMAFULL;
             DEFINE FIELD entry ON journal_line TYPE string;
             DEFINE FIELD debit ON journal_line TYPE number;
             DEFINE FIELD credit ON journal_line TYPE number;",
        )
        .await?
        .check()?;

    let refused = t
        .conn()
        .query(
            r#"BEGIN;
               CREATE journal_line SET entry = 'e1', debit = 100, credit = 0;
               CREATE journal_line SET entry = 'e1', debit = 0, credit = 90;
               LET $sums = (SELECT math::sum(debit) AS d, math::sum(credit) AS c
                            FROM journal_line WHERE entry = 'e1' GROUP ALL)[0];
               IF $sums.d != $sums.c { THROW '{"code":"ledger.unbalanced"}' };
               COMMIT;"#,
        )
        .await?
        .check();
    assert!(refused.is_err(), "an unbalanced entry must be refused");

    let rows: Vec<serde_json::Value> = t
        .conn()
        .query("SELECT * FROM journal_line")
        .await?
        .take(0)?;
    assert!(
        rows.is_empty(),
        "the refused entry must leave nothing behind"
    );
    Ok(())
}

/// 5. Uniqueness inside a tenant. Because a tenant is a database, the index is
/// simply unique: no composite key, no predicate to get wrong.
#[tokio::test]
async fn a_code_is_unique_inside_a_tenant_and_free_in_another() -> Result<()> {
    let db = Db::in_memory().await?;
    let schema = "DEFINE TABLE partner SCHEMAFULL;
                  DEFINE FIELD code ON partner TYPE string;
                  DEFINE INDEX partner_code ON partner FIELDS code UNIQUE;";

    let a = tenant(&db, "acme").await?;
    a.conn().query(schema).await?.check()?;
    a.conn()
        .query("CREATE partner SET code = 'C-1'")
        .await?
        .check()?;
    let duplicate = a
        .conn()
        .query("CREATE partner SET code = 'C-1'")
        .await?
        .check();
    assert!(duplicate.is_err(), "a code must not repeat inside a tenant");

    let b = tenant(&db, "globex").await?;
    b.conn().query(schema).await?.check()?;
    b.conn()
        .query("CREATE partner SET code = 'C-1'")
        .await?
        .check()
        .expect("the same code must be free in another tenant");
    Ok(())
}

/// 6. Document numbers come from a sequence, not from counting rows. A hundred
/// requests arriving together must receive a hundred different numbers.
#[tokio::test]
async fn a_sequence_gives_every_caller_a_different_number() -> Result<()> {
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    t.conn()
        .query("DEFINE SEQUENCE invoice_no")
        .await?
        .check()?;

    let mut tasks = Vec::new();
    for _ in 0..100 {
        let conn = t.clone();
        tasks.push(tokio::spawn(async move {
            let mut response = conn
                .conn()
                .query(r#"RETURN sequence::nextval("invoice_no")"#)
                .await?;
            let value: Option<i64> = response.take(0)?;
            Ok::<_, surrealdb::Error>(value.unwrap_or(-1))
        }));
    }

    let mut numbers = Vec::new();
    for task in tasks {
        numbers.push(task.await.expect("task panicked")?);
    }
    numbers.sort_unstable();
    let distinct = {
        let mut copy = numbers.clone();
        copy.dedup();
        copy.len()
    };
    assert_eq!(distinct, 100, "every caller must get its own number");

    // Gapless, not merely distinct: a document series with holes in it is a
    // legal problem in Turkey, so the stronger property is the one to assert.
    let first = numbers[0];
    let expected: Vec<i64> = (first..first + 100).collect();
    assert_eq!(
        numbers, expected,
        "a hundred callers must receive a hundred consecutive numbers"
    );
    Ok(())
}

/// 7. A test costs a database. If that is not fast, nobody writes the tests
/// that keep the rules honest, which is how the previous suite ended up needing
/// a PostgreSQL server and a CREATEDB grant.
#[tokio::test]
async fn opening_a_database_for_one_test_is_fast() -> Result<()> {
    let started = Instant::now();
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    t.conn()
        .query("DEFINE TABLE partner SCHEMALESS")
        .await?
        .check()?;
    let elapsed = started.elapsed();
    assert!(
        elapsed < deadline(1_000),
        "took {elapsed:?}, which is too slow for a test"
    );
    Ok(())
}

/// 8. A module's schema is applied by the server, twice if need be, with a
/// version record and no migration files to order.
#[tokio::test]
async fn applying_a_schema_twice_changes_nothing() -> Result<()> {
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    let surql = "DEFINE TABLE IF NOT EXISTS partner SCHEMAFULL;
                 DEFINE FIELD IF NOT EXISTS name ON partner TYPE string;";

    assert!(
        schema::apply(&t, "partners", 1, surql).await?,
        "first run applies"
    );
    assert!(
        !schema::apply(&t, "partners", 1, surql).await?,
        "second run is a no-op"
    );
    assert_eq!(schema::current_version(&t, "partners").await?, Some(1));

    // A newer version applies on top of the same database.
    assert!(
        schema::apply(&t, "partners", 2, surql).await?,
        "a newer version applies"
    );
    assert_eq!(schema::current_version(&t, "partners").await?, Some(2));
    Ok(())
}

/// 9. A tenant can be taken out whole and removed whole: the export is the
/// takeout promise, and the removal is what "delete my account" has to mean.
#[tokio::test]
async fn a_tenant_can_be_exported_and_removed() -> Result<()> {
    let db = Db::in_memory().await?;
    let t = tenant(&db, "acme").await?;
    t.conn()
        .query("DEFINE TABLE partner SCHEMALESS; CREATE partner SET name = 'Acme'")
        .await?
        .check()?;

    // The export streams, which is the right shape for a tenant with years of
    // data behind it; a test can afford to collect the whole thing.
    let mut backup = t.conn().export(()).await?;
    let mut dump = Vec::new();
    while let Some(chunk) = futures::StreamExt::next(&mut backup).await {
        dump.extend_from_slice(&chunk?);
    }
    let dump = String::from_utf8_lossy(&dump);
    assert!(
        dump.contains("Acme"),
        "the export must contain the tenant's data"
    );

    t.conn().query("REMOVE DATABASE t_acme").await?.check()?;
    let gone = t.conn().query("SELECT * FROM partner").await?.check();
    assert!(
        gone.is_err(),
        "nothing may survive the removal, not even the database"
    );
    Ok(())
}

/// A decimal's places, measured on surrealdb 3.3.0 (spec 010): a decimal
/// comes back without its trailing zeros, `7.20` as `7.2`, whether it was kept
/// in a record or made from text inside the query that returns it. Only text
/// keeps them. A result keeps the text it was entered as beside the number for
/// exactly this reason, and the number is read back from that text in Rust,
/// where a decimal keeps its places.
#[tokio::test]
async fn a_decimal_loses_its_places_in_the_database_and_text_keeps_them() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = tenant(&db, "places").await?;
    let mut response = handle
        .conn()
        .query(
            "CREATE reading:one SET value = <decimal> '7.20', text = '7.20';
             SELECT VALUE <string> value FROM reading:one;
             SELECT VALUE <string> <decimal> text FROM reading:one;
             SELECT VALUE text FROM reading:one;",
        )
        .await?;
    let stored: Vec<String> = response.take(1)?;
    let from_text: Vec<String> = response.take(2)?;
    let text: Vec<String> = response.take(3)?;
    assert_eq!(stored, ["7.2"], "a stored decimal drops its trailing zero");
    assert_eq!(
        from_text,
        ["7.2"],
        "and so does one made from text in the query"
    );
    assert_eq!(text, ["7.20"], "the text keeps it");
    let read: rust_decimal::Decimal = text[0].parse().expect("a decimal");
    assert_eq!(
        read.to_string(),
        "7.20",
        "and a decimal read from it in Rust"
    );
    Ok(())
}

/// A unique index over several fields holds nothing where one of them is
/// empty, measured on surrealdb 3.3.0 (spec 009). Two approval tiers for one
/// subject at one amount, neither narrowed to a transition, were both let in
/// by `approval_policy_subject`, while the same two narrowed to one transition
/// collided (docs/invariants.md 157). A field computed to a value where the
/// other is empty is what the index can hold; `1000` and `1000.00` are one
/// amount to it; and a row written before that field existed takes it on its
/// next write.
#[tokio::test]
async fn a_unique_index_over_an_empty_field_holds_nothing() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = tenant(&db, "tiers").await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE tier SCHEMAFULL;
             DEFINE FIELD subject ON tier TYPE string;
             DEFINE FIELD transition ON tier TYPE option<string>;
             DEFINE FIELD amount ON tier TYPE decimal;
             DEFINE INDEX tier_key ON tier FIELDS subject, transition, amount UNIQUE;
             DEFINE TABLE scoped SCHEMAFULL;
             DEFINE FIELD subject ON scoped TYPE string;
             DEFINE FIELD transition ON scoped TYPE option<string>;
             DEFINE FIELD amount ON scoped TYPE decimal;
             DEFINE FIELD scope ON scoped TYPE string VALUE $this.transition ?? '';
             DEFINE INDEX scoped_key ON scoped FIELDS subject, scope, amount UNIQUE;",
        )
        .await?
        .check()?;
    let write = |text: &'static str| {
        let handle = handle.clone();
        async move {
            handle
                .conn()
                .query(text)
                .await
                .map_err(AppError::from)?
                .check()
                .map(|_| ())
                .map_err(AppError::from)
        }
    };
    write("CREATE tier:a SET subject = 's', amount = 1000dec").await?;
    assert!(
        write("CREATE tier:b SET subject = 's', amount = 1000dec")
            .await
            .is_ok(),
        "the same key twice, with an empty field in it, was let in: the index holds nothing there"
    );
    write("CREATE tier:c SET subject = 's', transition = 't', amount = 1000dec").await?;
    assert!(
        write("CREATE tier:d SET subject = 's', transition = 't', amount = 1000dec")
            .await
            .is_err(),
        "with every field set, the same index holds"
    );

    write("CREATE scoped:a SET subject = 's', amount = 1000dec").await?;
    assert!(
        write("CREATE scoped:b SET subject = 's', amount = 1000.00dec")
            .await
            .is_err(),
        "a field computed where the other is empty holds, and 1000.00 is 1000 to it"
    );
    write("CREATE scoped:c SET subject = 's', transition = 't', amount = 1000dec").await?;
    assert!(
        write("CREATE scoped:d SET subject = 's', transition = 't', amount = 1000dec")
            .await
            .is_err()
    );

    // A row from before the computed field takes it on its next write.
    write(
        "DEFINE TABLE late SCHEMAFULL;
         DEFINE FIELD transition ON late TYPE option<string>;
         DEFINE FIELD n ON late TYPE int DEFAULT 0;
         CREATE late:one SET n = 1;
         DEFINE FIELD scope ON late TYPE string VALUE $this.transition ?? '';
         UPDATE late:one SET n = 2;",
    )
    .await?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE scope FROM late:one")
        .await?;
    let scope: Vec<String> = response.take(0)?;
    assert_eq!(scope, [""]);
    Ok(())
}

/// A decimal filter judges the value, not the way it was written (spec 137).
///
/// One decimal has many spellings: `20` and `20.00`, `0` and `0.000` and `-0`.
/// SurrealDB 3.3.0 judged some filters on the stored bytes before it read the
/// record, and a decimal's bytes carry its scale and the sign of a zero, so a
/// filter could miss a row whose value it matched (trader read it in the
/// source; 3.3.4 fixed it). These are the shapes the product filters decimals
/// with: stock's `qty != 0dec` over what a ledger summed, tax's
/// `rate = <decimal> $rate` with a normalised rate, the list cursor's
/// `= type::decimal($after)` (`page::read`, by `approval_policy.from_amount`),
/// and `IN`. Every wrong answer is collected, so a failure names them all.
#[tokio::test]
async fn a_decimal_filter_judges_the_value_not_how_it_was_written() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = tenant(&db, "decimals").await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE on_hand SCHEMAFULL;
             DEFINE FIELD qty ON on_hand TYPE decimal;
             DEFINE TABLE rate SCHEMAFULL;
             DEFINE FIELD value ON rate TYPE decimal;
             CREATE on_hand:summed SET qty = 5.000dec - 5.000dec;
             CREATE on_hand:negative SET qty = -0dec;
             CREATE on_hand:scaled SET qty = 0.000dec;
             CREATE on_hand:plain SET qty = 0dec;
             CREATE on_hand:some SET qty = 2.50dec;
             CREATE rate:long SET value = 20.00dec;
             CREATE rate:short SET value = 8dec;
             CREATE rate:other SET value = 1.50dec;",
        )
        .await?
        .check()?;

    let cases: [(&str, &str, &str, &[&str]); 13] = [
        ("on_hand", "qty != 0dec", "", &["some"]),
        ("on_hand", "qty != 0.00dec", "", &["some"]),
        ("on_hand", "qty != -0dec", "", &["some"]),
        ("on_hand", "!(qty = 0dec)", "", &["some"]),
        (
            "on_hand",
            "qty = 0dec",
            "",
            &["negative", "plain", "scaled", "summed"],
        ),
        ("rate", "value = 20.0dec", "", &["long"]),
        ("rate", "value IN [8.00dec]", "", &["short"]),
        ("rate", "value = <decimal> $v", "20", &["long"]),
        ("rate", "value = <decimal> $v", "8.0", &["short"]),
        ("rate", "value = type::decimal($v)", "20.0", &["long"]),
        ("rate", "value != <decimal> $v", "20", &["other", "short"]),
        ("rate", "value IN [<decimal> $v, 99dec]", "20", &["long"]),
        (
            "rate",
            "value NOT IN [<decimal> $v]",
            "8.00",
            &["long", "other"],
        ),
    ];
    let mut wrong = Vec::new();
    for (table, filter, value, want) in cases {
        let mut response = handle
            .conn()
            .query(format!(
                "SELECT VALUE record::id(id) FROM {table} WHERE {filter}"
            ))
            .bind(("v", value.to_string()))
            .await?;
        let mut found: Vec<String> = response.take(0)?;
        found.sort();
        if found != want {
            wrong.push(format!(
                "{table} WHERE {filter} with $v = {value:?}: {found:?}, not {want:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "decimal filters judged the spelling:\n{}",
        wrong.join("\n")
    );
    Ok(())
}

/// The modules' schema and extension files and the workspace's own, each with
/// its whole-line comments taken out.
fn workspace_schemas() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files: Vec<_> = std::fs::read_dir(root.join("../modules"))
        .expect("the modules")
        .flatten()
        .flat_map(|one| ["schema.surql", "extends.surql"].map(|name| one.path().join(name)))
        .filter(|one| one.exists())
        .chain([root.join("schema/tenant.surql")])
        .map(|file| {
            let text = std::fs::read_to_string(&file)
                .expect("a schema file")
                .lines()
                .filter(|line| !line.trim_start().starts_with("--") || *line == "-- recompute")
                .map(|line| format!("{line}\n"))
                .collect();
            (file.display().to_string(), text)
        })
        .collect();
    assert!(files.len() > 50, "only {} schema files read", files.len());
    files
}

/// A definition without its closures: `LET $sum = |$row| …;` goes, up to its
/// semicolon.
fn without_closures(text: &str) -> String {
    let mut pieces = text.split("= |$");
    let mut out = pieces.next().unwrap_or_default().to_string();
    for piece in pieces {
        out.push_str(piece.split_once(';').map_or("", |(_, rest)| rest));
    }
    out
}

/// The tables with a company rule that a computed field's own text queries.
fn ruled_reads<'a>(
    definition: &str,
    ruled: &'a std::collections::BTreeSet<String>,
) -> Vec<&'a str> {
    let Some((_, body)) = definition.split_once(" COMPUTED ") else {
        return Vec::new();
    };
    let body = without_closures(body);
    let words: Vec<&str> = body
        .split_whitespace()
        .filter(|one| *one != "ONLY")
        .collect();
    words
        .windows(2)
        .filter(|pair| pair[0].trim_start_matches(['(', '{']) == "FROM")
        .filter_map(|pair| {
            let table = pair[1].trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
            ruled.get(table).map(String::as_str)
        })
        .collect()
}

/// SurrealDB answers a person's company session with an internal error when it
/// reads or writes a row whose computed field queries a table with a row rule
/// (measured on 4.1.5). The same query inside a closure of the field runs, and
/// keeps the rule: `purchase_invoice.owed`, `project_task.waiting_on`.
#[test]
fn no_computed_field_queries_a_table_with_a_row_rule_outside_a_closure() {
    let files = workspace_schemas();
    let ruled: std::collections::BTreeSet<String> = files
        .iter()
        .flat_map(|(_, text)| text.split("DEFINE TABLE ").skip(1))
        .filter_map(|one| {
            let head = one.split(';').next()?;
            let name = head
                .trim_start_matches("OVERWRITE ")
                .trim_start_matches("IF NOT EXISTS ")
                .split_whitespace()
                .next()?;
            head.contains(" WHERE ").then(|| name.to_string())
        })
        .collect();
    assert!(ruled.len() > 50, "only {} ruled tables read", ruled.len());

    // The reader sees the shape it is for, and lets the closure through.
    let edge = std::collections::BTreeSet::from(["edge".to_string()]);
    let plain = "FIELD x ON t COMPUTED { RETURN (SELECT VALUE n FROM edge WHERE t = $this.id); }";
    let closed = "FIELD x ON t COMPUTED { LET $f = |$t: record| (SELECT VALUE n \
                  FROM edge WHERE t = $t); RETURN $f($this.id); }";
    assert_eq!(ruled_reads(plain, &edge), ["edge"]);
    assert!(ruled_reads(closed, &edge).is_empty());

    let mut found = Vec::new();
    for (file, text) in &files {
        for one in text
            .split("DEFINE ")
            .filter(|one| one.starts_with("FIELD "))
        {
            for table in ruled_reads(one, &ruled) {
                let head = one.lines().next().unwrap_or_default();
                found.push(format!("{file}: {head} reads {table}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The names a field or an event reads without setting them itself, apart from
/// what the database gives every definition.
fn borrowed_names(definition: &str) -> Vec<String> {
    const GIVEN: [&str; 14] = [
        "event",
        "before",
        "after",
        "value",
        "this",
        "input",
        "parent",
        "self",
        "auth",
        "session",
        "token",
        "access",
        "request",
        "reference",
    ];
    fn name_at(text: &str) -> &str {
        let end = text
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(text.len());
        &text[..end]
    }
    // What stands between quotes is words, not a variable.
    let code: String = definition.split('\'').step_by(2).collect();
    let mut set: Vec<&str> = ["LET $", "FOR $"]
        .iter()
        .flat_map(|word| code.split(word).skip(1))
        .map(name_at)
        .collect();
    for (at, _) in code.match_indices("|$") {
        let params = code[at + 1..].split('|').next().unwrap_or_default();
        set.extend(params.split('$').skip(1).map(name_at));
    }
    code.split('$')
        .skip(1)
        .map(name_at)
        .filter(|read| !read.is_empty() && !GIVEN.contains(read) && !set.contains(read))
        .map(str::to_string)
        .collect()
}

/// A field or an event does not see a variable of the query that set it off,
/// set by `LET` or bound: it reads none (measured on 4.1.5; 3 did see it). A
/// guard that asked one would stay shut, or stand open, without a word.
#[tokio::test]
async fn no_definition_reads_a_variable_of_the_query_that_set_it_off() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = tenant(&db, "acme").await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE told SCHEMALESS;
             DEFINE TABLE said SCHEMALESS;
             DEFINE FIELD heard ON said VALUE $mine ?? 'nothing';
             DEFINE EVENT tell ON TABLE said WHEN true
                 THEN { CREATE told SET heard = $mine ?? 'nothing' };",
        )
        .await?
        .check()?;
    handle
        .conn()
        .query("BEGIN; LET $mine = 'a word'; CREATE said; COMMIT;")
        .await?
        .check()?;
    handle
        .conn()
        .query("CREATE said")
        .bind(("mine", "a word"))
        .await?
        .check()?;
    let mut answer = handle
        .conn()
        .query("SELECT VALUE heard FROM said; SELECT VALUE heard FROM told;")
        .await?;
    assert_eq!(answer.take::<Vec<String>>(0)?, ["nothing", "nothing"]);
    assert_eq!(answer.take::<Vec<String>>(1)?, ["nothing", "nothing"]);

    // The reader sees the shape it is for, and what a definition sets itself.
    assert_eq!(
        borrowed_names("EVENT x ON t WHEN $rebuild != true THEN { THROW '$no' }"),
        ["rebuild"]
    );
    assert!(
        borrowed_names(
            "FIELD x ON t VALUE { LET $f = |$a: int, $b| $a + $b; RETURN $f($value, 1) }"
        )
        .is_empty()
    );

    let mut found = Vec::new();
    for (file, text) in workspace_schemas() {
        let definitions = text.split("\n-- recompute").next().unwrap_or_default();
        for one in definitions
            .split("DEFINE ")
            .filter(|one| one.starts_with("FIELD ") || one.starts_with("EVENT "))
        {
            for name in borrowed_names(one) {
                let head = one.lines().next().unwrap_or_default();
                found.push(format!("{file}: ${name} in {head}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    Ok(())
}
