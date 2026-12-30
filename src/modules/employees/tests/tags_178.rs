//! Employee tags (spec 178, C38): a catalogue, many on one card, and a list
//! narrowed to one tag.

use xlarge_module_employees::model::{Filter, NewEmployee, NewEmployeeTag, SetTags};
use xlarge_module_employees::{actions, tags};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

async fn workspace() -> Result<Handle> {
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
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    Ok(handle)
}

fn card(name: &str) -> NewEmployee {
    NewEmployee {
        name: name.into(),
        phone: None,
        position: None,
        department: None,
        manager: None,
        hired_at: Some("2020-01-01".into()),
    }
}

fn page() -> Page {
    Page {
        cursor: None,
        limit: Some(50),
        query: None,
    }
}

fn code_of(err: &AppError) -> &str {
    err.code.as_str()
}

#[tokio::test]
async fn a_catalogue_tags_one_card_many_times_and_the_list_keeps_that_tag() -> Result<()> {
    let handle = workspace().await?;
    let blank = tags::add_tag(&handle, NewEmployeeTag { name: "  ".into() })
        .await
        .expect_err("a name");
    assert_eq!(code_of(&blank), "employees.tag_name");

    let shift = tags::add_tag(
        &handle,
        NewEmployeeTag {
            name: "Shift".into(),
        },
    )
    .await?;
    let again = tags::add_tag(
        &handle,
        NewEmployeeTag {
            name: " shift ".into(),
        },
    )
    .await
    .expect_err("the same name");
    assert_eq!(code_of(&again), "employees.tag_taken");
    let night = tags::add_tag(
        &handle,
        NewEmployeeTag {
            name: "Night".into(),
        },
    )
    .await?;
    let catalogue = tags::tags(&handle).await?;
    assert_eq!(catalogue.len(), 2);

    let ada = actions::create(&handle, "system", card("Ada")).await?;
    let ben = actions::create(&handle, "system", card("Ben")).await?;
    assert!(ada.tags.is_empty());

    let both = tags::set_tags(
        &handle,
        SetTags {
            id: ada.id.clone(),
            version: ada.version,
            tags: vec![shift.id.clone(), night.id.clone(), shift.id.clone()],
        },
    )
    .await?;
    assert_eq!(both.tags.len(), 2, "once each");
    assert!(both.tags.contains(&shift.id) && both.tags.contains(&night.id));
    assert_eq!(both.version, ada.version + 1);

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/card.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let field = control("tags");
    assert_eq!(field["input"], "records");
    assert_eq!(field["from"], "employees.tags");
    assert_eq!(field["value"], "id");
    let form = control("set_tags");
    assert_eq!(form["submit"], "employees.set_tags");
    for employee in [&both, &ben] {
        let data = serde_json::json!({"employee":actions::get(&handle,&employee.id).await?,"employees.tags":catalogue});
        assert_eq!(
            data.pointer(field["default"].as_str().expect("initial tags")),
            Some(&serde_json::json!(employee.tags))
        );
        assert_eq!(
            data.pointer(form["version"].as_str().expect("version")),
            Some(&serde_json::json!(employee.version))
        );
        let shown = form["when"].as_str().expect("visibility");
        assert!(data.pointer(shown).is_some());
        assert!(
            serde_json::json!({"employees.tags":[]})
                .pointer(shown)
                .is_none()
        );
    }
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/list.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    assert_eq!(control("filter")["filters"], "table");
    assert_eq!(control("tag")["field"], "tag");
    assert_eq!(control("tag")["from"], "employees.tags");
    let only_night = tags::set_tags(
        &handle,
        SetTags {
            id: ada.id.clone(),
            version: both.version,
            tags: vec![night.id.clone()],
        },
    )
    .await?;
    assert_eq!(only_night.tags, vec![night.id.clone()]);

    let stale = tags::set_tags(
        &handle,
        SetTags {
            id: ada.id.clone(),
            version: ada.version,
            tags: vec![shift.id.clone()],
        },
    )
    .await
    .expect_err("the version moved");
    assert_eq!(code_of(&stale), "employees.stale");
    assert_eq!(
        actions::get(&handle, &ada.id).await?.tags,
        vec![night.id.clone()]
    );

    let on_night = actions::list(
        &handle,
        page(),
        &Filter {
            tag: Some(night.id.clone()),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(
        on_night
            .rows
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec![ada.id.as_str()]
    );
    let on_shift = actions::list(
        &handle,
        page(),
        &Filter {
            tag: Some(shift.id),
            ..Filter::default()
        },
    )
    .await?;
    assert!(on_shift.rows.is_empty(), "{:?}", on_shift.rows);
    assert!(actions::get(&handle, &ben.id).await?.tags.is_empty());

    match handle.guarded("DELETE employee_tag;").run().await {
        Err(err) => assert_eq!(code_of(&err), "employees.tag_kept"),
        Ok(_) => panic!("a tag is kept"),
    }
    Ok(())
}
