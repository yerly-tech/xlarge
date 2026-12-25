//! A product carries tags. A new set replaces the old one. An archived tag
//! cannot be added, and a tag is never deleted (spec 178).

use xlarge_module_products::actions;
use xlarge_module_products::model::{NewRecord, NewTag, TagChange};
use xlarge_module_products::tags;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    Ok(handle)
}

#[tokio::test]
async fn a_product_carries_the_tags_it_is_given_and_a_new_set_replaces_them() -> Result<()> {
    let handle = ready().await?;
    let cold = tags::add(
        &handle,
        NewTag {
            name: " Cold ".into(),
        },
    )
    .await?;
    assert_eq!(cold.name, "Cold");
    let hazard = tags::add(
        &handle,
        NewTag {
            name: "Hazard".into(),
        },
    )
    .await?;
    let again = tags::add(
        &handle,
        NewTag {
            name: " cold".into(),
        },
    )
    .await
    .expect_err("one name once");
    assert_eq!(again.code, "products.tag_taken");

    let made = actions::create(
        &handle,
        NewRecord {
            sku: "SALT".into(),
            name: "Salt".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    assert!(made.tags.is_empty());
    tags::set(
        &handle,
        &made.id,
        made.version,
        vec![cold.id.clone(), hazard.id.clone(), cold.id.clone()],
    )
    .await?;
    let carrying = actions::get(&handle, &made.id).await?;
    assert_eq!(carrying.tags, vec![cold.id.clone(), hazard.id.clone()]);
    assert_eq!(carrying.version, made.version + 1);

    tags::set(
        &handle,
        &made.id,
        carrying.version,
        vec![hazard.id.clone(), cold.id.clone()],
    )
    .await?;
    let reversed = actions::get(&handle, &made.id).await?;
    assert_eq!(reversed.tags, vec![hazard.id.clone(), cold.id.clone()]);

    tags::set(&handle, &made.id, reversed.version, vec![hazard.id.clone()]).await?;
    let one = actions::get(&handle, &made.id).await?;
    assert_eq!(one.tags, vec![hazard.id.clone()]);

    let stale = tags::set(&handle, &made.id, made.version, vec![cold.id.clone()]).await;
    assert_eq!(stale.expect_err("an old version").code, "products.stale");
    assert_eq!(
        actions::get(&handle, &made.id).await?.tags,
        vec![hazard.id.clone()]
    );

    let archived = tags::update(
        &handle,
        TagChange {
            id: cold.id.clone(),
            version: cold.version,
            name: None,
            archived: Some(true),
        },
    )
    .await?;
    assert!(archived.archived);
    let refused = tags::set(&handle, &made.id, one.version, vec![cold.id]).await;
    assert_eq!(
        refused.expect_err("an archived tag").code,
        "products.tag_archived"
    );
    assert_eq!(
        actions::get(&handle, &made.id).await?.tags,
        vec![hazard.id],
        "a refused set leaves the tags that were there"
    );

    let kept = handle.guarded("DELETE product_tag;").run().await;
    let Err(err) = kept else {
        panic!("a tag was deleted");
    };
    assert_eq!(err.code, "products.tag_kept");
    Ok(())
}
