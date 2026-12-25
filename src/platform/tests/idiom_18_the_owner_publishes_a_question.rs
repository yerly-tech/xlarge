//! Idiom 18, **measured and not adopted**: a module that owns a table could
//! publish the questions others may ask of it as database functions, and a
//! caller could ask them inside its own transaction.
//!
//! It was proposed on 2026-09-18 as the way to settle contract rule 10, on the
//! argument that a lookup inside the writing transaction keeps idioms 11 and 12
//! safe. The design review refuted that argument. A read inside a transaction
//! takes part in no conflict detection — SurrealDB notices two transactions
//! writing one key, never one reading what the other wrote (idiom 12) — so a
//! function adds no concurrency protection and removes none. And no
//! cross-module lookup in this product runs inside a transaction: every one
//! maps a code a person typed to an id, before the write, and the write then
//! re-checks the link with `record::exists` (idiom 11). Rule 10 settled instead
//! on the owner publishing Rust lookups and readable fields, and a module
//! defines no database function at all.
//!
//! What was measured is kept, for the day a rule genuinely needs a lookup by
//! code inside a transaction. That day also needs `fn::<key>::<question>`
//! naming, a check that the body writes nothing, and a readable refusal for a
//! function that is missing:
//!
//! 1. a function sees rows written earlier in the caller's own transaction, and
//!    a refusal after it takes everything with it;
//! 2. it is callable from another table's event body, which is where a guard
//!    lives;
//! 3. it returns a record link or `NONE`, and a list of objects, with bound
//!    parameters passed through;
//! 4. it belongs to one tenant's database and no other can see it;
//! 5. a second `DEFINE FUNCTION OVERWRITE` of the same name replaces the first
//!    without a word — the fact behind rule 10's "a name is defined in exactly
//!    one file";
//! 6. asking a function nobody defined fails as `db.unexpected`, naming it.

use xlarge_platform::AppError;
use xlarge_platform::db::{Committed, Db, Handle, TenantId};
use xlarge_platform::error::Result;

fn refusal(result: Result<Committed>, why: &str) -> AppError {
    match result {
        Ok(_) => panic!("{why}"),
        Err(err) => err,
    }
}

/// The owner: a table and the questions it answers. The caller: a table of its
/// own that links to the owner's rows. Written the way two modules write them —
/// two schema files, applied one after the other.
const OWNER: &str = r#"
DEFINE TABLE OVERWRITE widget SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON widget TYPE string;
DEFINE FIELD OVERWRITE code_key ON widget VALUE string::lowercase(code);
DEFINE INDEX OVERWRITE widget_code ON widget FIELDS code_key UNIQUE;

DEFINE FUNCTION OVERWRITE fn::owner_widget_by_code($code: string) -> option<record<widget>> {
    RETURN (SELECT VALUE id FROM widget WHERE code_key = string::lowercase($code) ORDER BY id LIMIT 1)[0];
};

DEFINE FUNCTION OVERWRITE fn::owner_widgets_matching($code: string) -> array<object> {
    RETURN SELECT record::id(id) AS id, code FROM widget
           WHERE code_key = string::lowercase($code) ORDER BY code;
};
"#;

const CALLER: &str = r#"
DEFINE TABLE OVERWRITE gadget SCHEMAFULL;
DEFINE FIELD OVERWRITE widget ON gadget TYPE record<widget> ASSERT record::exists($value);
DEFINE FIELD OVERWRITE note ON gadget TYPE option<string>;

-- A guard that asks the owner's question from inside an event body.
DEFINE EVENT OVERWRITE gadget_names_a_known_code ON TABLE gadget
    WHEN $event = "CREATE" AND $after.note != NONE
    THEN {
        IF fn::owner_widget_by_code($after.note) = NONE {
            THROW '{"code":"caller.no_such_widget","field":"note"}'
        };
    };
"#;

async fn ready(db: &Db, tenant: &str) -> Result<Handle> {
    let handle = db.tenant(&TenantId::parse(tenant)?).await?;
    handle.conn().query(OWNER).await?.check()?;
    handle.conn().query(CALLER).await?.check()?;
    Ok(handle)
}

#[tokio::test]
async fn an_owners_function_sees_the_callers_own_uncommitted_rows_and_a_refusal_takes_them_back()
-> Result<()> {
    let db = Db::in_memory().await?;
    let handle = ready(&db, "acme").await?;

    // Inside one transaction: the owner's row is written, the owner's question
    // is asked and finds it, the caller's row is written with the answer.
    handle
        .guarded(
            "CREATE widget:one SET code = 'W-1';
             LET $found = fn::owner_widget_by_code('w-1');
             IF $found = NONE { THROW '{\"code\":\"test.not_seen\"}' };
             CREATE gadget SET widget = $found;",
        )
        .run()
        .await?;

    // And a refusal after the question takes everything back, the owner's row
    // included: the function is part of the transaction, not a peek outside it.
    let refused = refusal(
        handle
            .guarded(
                "CREATE widget:two SET code = 'W-2';
                 LET $found = fn::owner_widget_by_code('W-2');
                 CREATE gadget SET widget = $found;
                 THROW '{\"code\":\"test.changed_my_mind\"}';",
            )
            .run()
            .await,
        "the transaction should have been refused",
    );
    assert_eq!(refused.code, "test.changed_my_mind");
    let left: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code FROM widget ORDER BY code")
        .await?
        .take(0)?;
    assert_eq!(
        left.len(),
        1,
        "a refused transaction left a row behind: {left:?}"
    );
    Ok(())
}

#[tokio::test]
async fn an_owners_function_is_callable_from_another_tables_event_body() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = ready(&db, "acme").await?;
    handle
        .conn()
        .query("CREATE widget:one SET code = 'W-1'")
        .await?
        .check()?;

    // The guard asks the owner, and a known code is let through.
    handle
        .guarded("CREATE gadget SET widget = widget:one, note = 'w-1'")
        .run()
        .await?;

    // An unknown one is refused by the guard's own THROW, with its own code —
    // not by an error out of the function.
    let refused = refusal(
        handle
            .guarded("CREATE gadget SET widget = widget:one, note = 'W-404'")
            .run()
            .await,
        "an unknown code went past the guard",
    );
    assert_eq!(refused.code, "caller.no_such_widget");
    assert_eq!(refused.field.as_deref(), Some("note"));
    Ok(())
}

#[tokio::test]
async fn an_owners_function_returns_a_link_or_none_and_a_list_with_bound_values() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = ready(&db, "acme").await?;
    handle
        .conn()
        .query("CREATE widget:one SET code = 'W-1'")
        .await?
        .check()?;

    let found: Option<String> = handle
        .conn()
        .query("RETURN <string>record::id(fn::owner_widget_by_code($code))")
        .bind(("code", "W-1"))
        .await?
        .take(0)?;
    assert_eq!(found.as_deref(), Some("one"));

    let missing: Vec<serde_json::Value> = handle
        .conn()
        .query("RETURN fn::owner_widget_by_code($code) = NONE")
        .bind(("code", "W-404"))
        .await?
        .take(0)?;
    assert_eq!(
        missing,
        vec![serde_json::json!(true)],
        "absent is NONE, not an error"
    );

    let matching: Vec<serde_json::Value> = handle
        .conn()
        .query("RETURN fn::owner_widgets_matching($code)")
        .bind(("code", "w-1"))
        .await?
        .take(0)?;
    assert_eq!(
        matching,
        vec![serde_json::json!({ "id": "one", "code": "W-1" })],
        "a list of objects, as the owner shaped it"
    );
    Ok(())
}

#[tokio::test]
async fn an_owners_function_belongs_to_one_workspace() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = ready(&db, "acme").await?;
    let rival = ready(&db, "rival").await?;
    for handle in [&acme, &rival] {
        handle
            .conn()
            .query("CREATE widget:one SET code = 'W-1'")
            .await?
            .check()?;
    }

    // The rival redefines the question in its own database. If a function were
    // shared across workspaces, Acme's guard would now be asking the rival's
    // question — so the measurement is that Acme still gets its own answer.
    rival
        .conn()
        .query(
            "DEFINE FUNCTION OVERWRITE fn::owner_widget_by_code($code: string) \
             -> option<record<widget>> { RETURN NONE; };",
        )
        .await?
        .check()?;

    let answered = |handle: &Handle| {
        let handle = handle.clone();
        async move {
            let found: Vec<serde_json::Value> = handle
                .conn()
                .query("RETURN fn::owner_widget_by_code('W-1') != NONE")
                .await?
                .take(0)?;
            Result::Ok(found == vec![serde_json::json!(true)])
        }
    };
    assert!(
        answered(&acme).await?,
        "the rival's definition reached Acme's database"
    );
    assert!(
        !answered(&rival).await?,
        "the rival's own definition did not take"
    );
    Ok(())
}

#[tokio::test]
async fn a_second_definition_of_the_same_name_replaces_the_first_without_a_word() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = ready(&db, "acme").await?;
    handle
        .conn()
        .query("CREATE widget:one SET code = 'W-1'")
        .await?
        .check()?;

    // Another module defines a function with the owner's name. SurrealDB takes
    // it, the owner's is gone, and the guard now asks a question the owner
    // never wrote. This is the hazard the contract's naming check exists for:
    // `fn::<owner>_…` may be defined only in the owner's schema.
    handle
        .conn()
        .query(
            "DEFINE FUNCTION OVERWRITE fn::owner_widget_by_code($code: string) \
             -> option<record<widget>> { RETURN widget:one; };",
        )
        .await?
        .check()?;
    handle
        .guarded("CREATE gadget SET widget = widget:one, note = 'anything at all'")
        .run()
        .await?;
    Ok(())
}

#[tokio::test]
async fn asking_a_function_nobody_defined_fails_and_says_so() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let asked = handle
        .guarded("RETURN fn::nobody_defined_this('x');")
        .run()
        .await;
    let refused = refusal(asked, "an undefined function answered");
    // Not a refusal a person can act on — it is a build that is missing a
    // module — so it is the unexpected kind. The database's sentence may quote
    // a value, so the answer carries the code and nothing else; the log names
    // the kind and the code for whoever reads it.
    assert_eq!(refused.code, "db.unexpected", "{refused:?}");
    assert!(
        refused.params.is_empty(),
        "the database's sentence reached the answer: {refused:?}"
    );
    Ok(())
}
