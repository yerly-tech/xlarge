//! A partner is found by its whole name from an index (issue 342), the rows
//! written before the index had anything to hold included.

use xlarge_module_partners::{SCHEMA, actions};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::page::Page;
use xlarge_platform::{names, schema};

async fn workspace() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    Ok(handle)
}

async fn found(handle: &Handle, name: &str) -> Result<Vec<String>> {
    let listing = actions::named(handle, Page::default(), false, name).await?;
    Ok(listing.rows.into_iter().map(|row| row.id).collect())
}

#[test]
fn the_name_asked_for_stays_out_of_the_chain() {
    let list = actions::definitions()
        .into_iter()
        .find(|def| def.name == "partners.list")
        .expect("the list");
    assert!(list.personal.contains(&"named") && list.personal.contains(&"name"));
}

#[tokio::test]
async fn a_whole_name_is_read_from_its_index() -> Result<()> {
    let handle = workspace().await?;
    actions::migrate(&handle).await?;
    let mut plan = handle
        .conn()
        .query(format!(
            "SELECT id FROM partner WHERE archived = false AND {} ORDER BY id DESC EXPLAIN FULL",
            names::NAMED
        ))
        .bind(("name_key", "acme"))
        .bind(("bare_name_key", "acme"))
        .await?;
    let plan: Option<serde_json::Value> = plan.take(0)?;
    let plan = plan.expect("a plan").to_string();
    assert!(plan.contains("partner_name_key"), "{plan}");
    assert!(!plan.contains("TableScan"), "{plan}");
    Ok(())
}

#[tokio::test]
async fn a_partner_from_before_the_key_is_found_and_a_second_run_changes_nothing() -> Result<()> {
    let handle = workspace().await?;
    // This file as version 12 wrote it: without the key and its index.
    let from = SCHEMA
        .find("DEFINE FIELD OVERWRITE name_key ON partner TYPE")
        .expect("the key");
    let index = "DEFINE INDEX OVERWRITE partner_name_key ON partner FIELDS name_key;";
    let to = SCHEMA.find(index).expect("its index") + index.len();
    let before = format!("{}{}", &SCHEMA[..from], &SCHEMA[to..]);
    schema::apply(&handle, "partners", 12, &before).await?;
    handle
        .conn()
        .query(
            "CREATE partner:old SET code = 'A', name = 'Ada Kafe';
             REMOVE EVENT partner_email_is_an_address ON partner;
             CREATE partner:kept SET code = 'B', name = 'Bad Mail', email = 'no address';",
        )
        .await?
        .check()?;

    schema::one_shot(actions::migrate(&handle)).await?;
    // The mail rule keeps the second row as it is, without a key. It is
    // answered whatever was asked, and the caller compares the names.
    assert_eq!(found(&handle, "ada KAFE").await?, ["old", "kept"]);
    assert_eq!(found(&handle, "ada kafe'yi").await?, ["old", "kept"]);
    assert_eq!(found(&handle, "Ada").await?, ["kept"]);

    let rows = || async {
        let mut response = handle
            .conn()
            .query("SELECT record::id(id) AS id, version, name_key, <string>updated_at AS at FROM partner ORDER BY id")
            .await?;
        let rows: Vec<serde_json::Value> = response.take(0)?;
        Ok::<_, xlarge_platform::error::AppError>(rows)
    };
    let once = rows().await?;
    assert!(!actions::migrate(&handle).await?);
    // The whole file once more, as a build with another text would send it.
    let again = format!("{SCHEMA}\n-- the same rules\n");
    let version = xlarge_module_partners::manifest()?.schema_version;
    assert!(schema::one_shot(schema::apply(&handle, "partners", version, &again)).await?);
    assert_eq!(rows().await?, once);
    Ok(())
}
