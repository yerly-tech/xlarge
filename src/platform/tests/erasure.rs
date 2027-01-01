//! Erasure's own rules (spec 030), held by the database whoever writes, and the
//! monthly job's measure, on tables of a test's own so that what is proven is
//! the platform's and not any module's.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::erasure::{self, Becomes, Catalog, Day, Link, Source};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::{ModuleManifest, tenant};

async fn ready() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("manager@example.com", Role::Manager),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: None,
            },
        )
        .await?;
    }
    Ok((db, handle))
}

/// What a refused statement said, in one line.
fn refusal(outcome: std::result::Result<surrealdb::IndexedResults, surrealdb::Error>) -> String {
    match outcome.and_then(|response| response.check()) {
        Ok(_) => String::from("let through"),
        Err(err) => err.to_string(),
    }
}

/// A log entry younger than three years cannot be removed or changed: not
/// straight to the table, not by the server's own hand, and not in the copy
/// kept outside the workspace. An older one can, which is what makes three
/// years the rule rather than for ever.
#[tokio::test]
async fn a_log_entry_younger_than_three_years_cannot_be_removed() -> Result<()> {
    let (db, handle) = ready().await?;
    handle
        .conn()
        .query(
            "CREATE erasure_log:young SET number = 1, kind = 'partner', record = 'p1',
                 fields = ['name'], reason = 'asked', requested_by = app_user:a,
                 decided_by = app_user:b, controller = 'Acme';
             CREATE erasure_log:old SET number = 2, kind = 'partner', record = 'p2',
                 fields = ['name'], reason = 'asked', requested_by = app_user:a,
                 decided_by = app_user:b, controller = 'Acme',
                 at = time::now() - 4y;",
        )
        .await?
        .check()?;
    let server = db.tenant_as_server(&TenantId::parse("acme")?).await?;
    for (who, writer) in [("the workspace", &handle), ("the server", &server)] {
        let said = refusal(writer.conn().query("DELETE erasure_log:young").await);
        assert!(said.contains("erasure.log_kept"), "{who}: {said}");
        let said = refusal(writer.conn().query("DELETE erasure_log").await);
        assert!(said.contains("erasure.log_kept"), "{who}: {said}");
        let said = refusal(
            writer
                .conn()
                .query("UPDATE erasure_log:young SET controller = 'Somebody else'")
                .await,
        );
        assert_ne!(said, "let through", "{who} changed an entry");
    }
    handle
        .conn()
        .query("DELETE erasure_log:old")
        .await?
        .check()?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM erasure_log")
        .await?;
    let left: Vec<String> = response.take(0)?;
    assert_eq!(left, vec!["young".to_string()]);

    let platform = db.platform().await?;
    platform
        .conn()
        .query(
            "CREATE erasure_copy:young SET tenant = 'acme', entry = 'young', number = 1,
                 at = time::now(), kind = 'partner', record = 'p1', fields = ['name'],
                 reason = 'asked', requested_by = 'a', decided_by = 'b', controller = 'Acme';",
        )
        .await?
        .check()?;
    let said = refusal(platform.conn().query("DELETE erasure_copy").await);
    assert!(said.contains("erasure.log_kept"), "{said}");
    Ok(())
}

/// The monthly job leaves out a person another module still keeps for a
/// younger row, asks for the rest in one request, and asks for nothing when
/// nothing is past its time.
#[tokio::test]
async fn a_person_another_module_keeps_is_not_asked_for() -> Result<()> {
    let (db, handle) = ready().await?;
    // The unattended request needs an active manager, not an invitation.
    identity::set_password(&handle, "manager@example.com", "a long enough password").await?;
    let schema = "
        DEFINE TABLE OVERWRITE person SCHEMAFULL;
        DEFINE FIELD OVERWRITE name ON person TYPE string;
        DEFINE FIELD OVERWRITE left_at ON person TYPE option<string>;
        DEFINE TABLE OVERWRITE visit SCHEMAFULL;
        DEFINE FIELD OVERWRITE person ON visit TYPE record<person>;
        DEFINE FIELD OVERWRITE day ON visit TYPE string;
    ";
    handle.conn().query(schema).await?.check()?;
    let people = ModuleManifest::parse(
        "key = \"people\"\nname = \"People\"\ngroup = \"master_data\"\n\
         edition = \"community\"\nschema_version = 1\n[extends]\n\
         [[personal]]\ntable = \"person\"\nfields = [\"name\"]\nkept_from = \"left_at\"\n",
    )?;
    let visits = ModuleManifest::parse(
        "key = \"visits\"\nname = \"Visits\"\ngroup = \"master_data\"\n\
         edition = \"community\"\nschema_version = 2\n[extends]\n\
         [[keeps]]\nsince_schema = 2\ntable = \"visit\"\nlink = \"person\"\nday = \"day\"\n",
    )?;
    let catalog = Catalog::read(&[
        Source {
            manifest: &people,
            schema: vec![
                "DEFINE TABLE OVERWRITE person SCHEMAFULL;
                DEFINE FIELD OVERWRITE name ON person TYPE string;
                DEFINE FIELD OVERWRITE left_at ON person TYPE option<string>;",
            ],
        },
        Source {
            manifest: &visits,
            schema: vec![
                "DEFINE TABLE OVERWRITE visit SCHEMAFULL;
                DEFINE FIELD OVERWRITE person ON visit TYPE record<person>;
                DEFINE FIELD OVERWRITE day ON visit TYPE string;",
            ],
        },
    ])
    .expect("a catalog");
    erasure::prepare(&handle).await?;
    let store = Store::in_memory();
    let ctx = Ctx::system(&db, &store, "acme").await?;

    let nothing = erasure::due(&ctx, &catalog).await?;
    assert_eq!(nothing.request, None);

    let today = ctx.today().date;
    let ago = |years: u32| {
        (today - chrono::Months::new(years * 12))
            .format("%Y-%m-%d")
            .to_string()
    };
    handle
        .conn()
        .query(
            "CREATE person:gone SET name = 'Gone', left_at = $long_ago;
             CREATE person:kept SET name = 'Kept', left_at = $long_ago;
             CREATE person:here SET name = 'Here';
             CREATE visit:recent SET person = person:kept, day = $lately;
             CREATE visit:old SET person = person:gone, day = $long_ago;",
        )
        .bind(("long_ago", ago(12)))
        .bind(("lately", ago(1)))
        .await?
        .check()?;

    let found = erasure::due(&ctx, &catalog).await?;
    assert_eq!(found.records, 1, "{found:?}");
    let mut response = handle
        .conn()
        .query("SELECT VALUE input.targets.id FROM approval_request WHERE subject = $subject")
        .bind(("subject", erasure::SUBJECT))
        .await?;
    let asked: Vec<Vec<String>> = response.take(0)?;
    assert_eq!(asked, vec![vec!["gone".to_string()]]);

    let again = erasure::due(&ctx, &catalog).await?;
    assert_eq!(again.request, None, "asked once is enough");

    // An older workspace never had visits. Once version two was applied,
    // losing the same table must stop the run.
    handle.conn().query("REMOVE TABLE visit").await?.check()?;
    xlarge_platform::schema::apply(&handle, "visits", 1, "DEFINE TABLE reception;").await?;
    assert_eq!(erasure::due(&ctx, &catalog).await?.records, 1);
    handle
        .conn()
        .query("UPDATE _schema_version:visits SET definitions_version = 2")
        .await?
        .check()?;
    let error = erasure::due(&ctx, &catalog)
        .await
        .expect_err("pending schema already defined visits");
    assert_eq!(error.code, "erasure.missing_table");
    xlarge_platform::schema::apply(&handle, "visits", 2, "DEFINE TABLE OVERWRITE reception;")
        .await?;
    let error = erasure::due(&ctx, &catalog)
        .await
        .expect_err("missing visits");
    assert_eq!(error.code, "erasure.missing_table");
    Ok(())
}

/// A retention the law cannot ask for is refused, not wrapped into a cutoff
/// that erases people's records too early or keeps them for ever.
#[tokio::test]
async fn retention_years_outside_one_to_fifty_are_refused() -> Result<()> {
    let (_db, handle) = ready().await?;
    let people = ModuleManifest::parse(
        "key = \"people\"\nname = \"People\"\ngroup = \"master_data\"\n\
         edition = \"community\"\nschema_version = 1\n[extends]\n\
         [[personal]]\ntable = \"person\"\nfields = [\"name\"]\nkept_from = \"left_at\"\n",
    )?;
    let catalog = Catalog::read(&[Source {
        manifest: &people,
        schema: vec![
            "DEFINE TABLE OVERWRITE person SCHEMAFULL;
             DEFINE FIELD OVERWRITE name ON person TYPE string;
             DEFINE FIELD OVERWRITE left_at ON person TYPE option<string>;",
        ],
    }])
    .expect("a catalog");
    erasure::prepare(&handle).await?;
    for years in [0, 51, i64::MAX] {
        let refused = erasure::set_retention(&handle, &catalog, "person", years)
            .await
            .expect_err("a retention outside one to fifty");
        assert_eq!(refused.code, "erasure.bad_years");
    }
    let kept = erasure::set_retention(&handle, &catalog, "person", 50).await?;
    assert_eq!(kept.years, 50);
    Ok(())
}

// ───────────────────────── the catalog, on its own ─────────────────────────

fn declaring(key: &str, personal: &str) -> ModuleManifest {
    ModuleManifest::parse(&format!(
        "key = \"{key}\"\nname = \"M\"\ngroup = \"master_data\"\nedition = \"community\"\n\
         schema_version = 1\n[extends]\n{personal}"
    ))
    .expect("a manifest")
}

const PEOPLE: &str = "
    DEFINE TABLE OVERWRITE person SCHEMAFULL;
    DEFINE FIELD OVERWRITE name ON person TYPE string ASSERT string::len($value) > 0;
    DEFINE FIELD OVERWRITE phone ON TABLE person TYPE option<string>
        VALUE IF $value = NONE THEN NONE ELSE string::trim($value) END;
    DEFINE FIELD OVERWRITE born ON person TYPE int;
    DEFINE FIELD OVERWRITE left_at ON person TYPE option<string>;
    DEFINE FIELD OVERWRITE version ON person TYPE int DEFAULT 1;
    DEFINE TABLE OVERWRITE visit SCHEMAFULL;
    DEFINE FIELD OVERWRITE person ON visit TYPE option<record<person>>;
    DEFINE FIELD OVERWRITE note ON visit TYPE option<string>;
    DEFINE FIELD OVERWRITE day ON visit TYPE string;
";

/// Text becomes a label, an optional field becomes nothing, a version is
/// noticed, and a link and a day are read from their types.
#[test]
fn a_declaration_is_read_against_the_schema() {
    let people = declaring(
        "people",
        "[[personal]]\ntable = \"person\"\nfields = [\"name\", \"phone\"]\n\
         kept_from = \"left_at\"\n\
         [[personal]]\ntable = \"visit\"\nfields = [\"note\"]\nof = \"person\"\n\
         [[keeps]]\ntable = \"visit\"\nlink = \"person\"\nday = \"day\"\n",
    );
    let catalog = Catalog::read(&[Source {
        manifest: &people,
        schema: vec![PEOPLE],
    }])
    .expect("a catalog");
    let person = catalog.table("person").expect("person");
    assert_eq!(
        person.fields,
        vec![
            ("name".to_string(), Becomes::Label),
            ("phone".to_string(), Becomes::Nothing)
        ]
    );
    assert!(person.versioned);
    assert_eq!(
        person.kept_from,
        Some(Day {
            field: "left_at".into(),
            instant: false
        })
    );
    let visit = catalog.table("visit").expect("visit");
    assert!(!visit.versioned);
    assert_eq!(
        visit.of,
        Some(Link {
            field: "person".into(),
            table: "person".into()
        })
    );
    assert_eq!(catalog.going_with("person").count(), 1);
    assert_eq!(catalog.keeps.len(), 1);
}

/// A name that is not a plain word never reaches a query body.
#[test]
fn a_name_that_is_not_a_plain_word_is_refused() {
    let people = declaring(
        "people",
        "[[personal]]\ntable = \"person\"\nfields = [\"name; REMOVE TABLE person\"]\n",
    );
    let wrong = Catalog::read(&[Source {
        manifest: &people,
        schema: vec![PEOPLE],
    }])
    .expect_err("refused");
    assert!(wrong[0].contains("is not a plain name"), "{wrong:?}");
}

/// Every way a declaration can be wrong is said, all at once.
#[test]
fn a_declaration_the_schema_does_not_bear_out_is_refused() {
    let people = declaring(
        "people",
        "[[personal]]\ntable = \"person\"\nfields = [\"name\", \"born\", \"shoe_size\"]\n\
         kept_from = \"name_of_dog\"\n\
         [[personal]]\ntable = \"visit\"\nfields = [\"note\"]\nof = \"note\"\n",
    );
    let other = declaring(
        "other",
        "[[personal]]\ntable = \"person\"\nfields = [\"name\"]\n",
    );
    let wrong = Catalog::read(&[
        Source {
            manifest: &people,
            schema: vec![PEOPLE],
        },
        Source {
            manifest: &other,
            schema: vec![],
        },
    ])
    .expect_err("refused");
    let said = wrong.join("\n");
    for expected in [
        "`born` of type int",
        "`shoe_size`, which the schema does not define",
        "`name_of_dog`, which is not a day",
        "`note`, which is not a link",
        "other: [[personal]] person is declared twice",
    ] {
        assert!(said.contains(expected), "missing {expected:?} in:\n{said}");
    }
}

#[test]
fn personal_and_keeps_tables_must_have_been_introduced_by_the_current_schema() {
    for version in [0, 2] {
        for declaration in [
            "[[personal]]\ntable = \"person\"\nfields = [\"name\"]",
            "[[personal]]\ntable = \"person\"\nfields = [\"name\"]\nkept_from = \"left_at\"\n\
             [[keeps]]\ntable = \"visit\"\nlink = \"person\"\nday = \"day\"",
        ] {
            let people = declaring(
                "people",
                &format!("{declaration}\nsince_schema = {version}\n"),
            );
            let wrong = Catalog::read(&[Source {
                manifest: &people,
                schema: vec![PEOPLE],
            }])
            .expect_err("outside the module's schema history");
            assert!(wrong[0].contains("since_schema"), "{wrong:?}");
        }
    }
}
