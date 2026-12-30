//! Every rule this module promises, with a test that tries to break it.
//!
//! Contract rule 2: a test that only walks the happy path proves nothing about
//! a rule. Each case below attempts the illegal write.

use rust_decimal::Decimal;
use xlarge_module_tax::actions;
use xlarge_module_tax::model::{Change, Filter, NewRecord};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::identity::Role;
use xlarge_platform::page::Page;

/// A tenant with this module's schema applied. One per test, in memory.
async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_module_tax::migrate(&handle).await?;
    Ok(handle)
}

fn per_cent(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn rate(code: &str, value: &str, side: &str) -> NewRecord {
    NewRecord {
        code: code.into(),
        name: format!("{code} rate"),
        rate: per_cent(value),
        side: side.into(),
        declaration_tag: None,
        formula: None,
    }
}

async fn in_use(handle: &Handle, filter: Filter) -> Result<Vec<String>> {
    Ok(actions::list(handle, Page::default(), filter)
        .await?
        .rows
        .into_iter()
        .map(|row| row.code)
        .collect())
}

// The Turkish half of rule 209: four for selling, four for buying.
#[tokio::test]
async fn the_turkish_rates_are_sown_once() -> Result<()> {
    let handle = ready().await?;
    assert_eq!(actions::seed(&handle).await?, 8);
    // Four for selling and four for buying, at 20, 10, 1 and 0 per cent.
    let selling = in_use(
        &handle,
        Filter {
            side: Some("sale".into()),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(selling, ["KDV0", "KDV1", "KDV10", "KDV20"]);
    let buying = in_use(
        &handle,
        Filter {
            side: Some("purchase".into()),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(buying, ["KDV0A", "KDV10A", "KDV1A", "KDV20A"]);
    let twenty = actions::by_code(&handle, "kdv20").await?.expect("KDV20");
    assert_eq!(twenty.rate, per_cent("20"));
    assert_eq!(twenty.side, "sale");

    // A second pass adds nothing: a module granted twice is not sown twice.
    assert_eq!(actions::seed(&handle).await?, 0);
    assert_eq!(in_use(&handle, Filter::default()).await?.len(), 8);
    Ok(())
}

#[tokio::test]
async fn a_code_is_one_rate_whatever_case_it_is_typed_in() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, rate(" kdv18 ", "18", "sale")).await?;
    assert_eq!(made.code, "KDV18");
    let again = actions::create(&handle, rate("KDV18", "18", "purchase"))
        .await
        .expect_err("a second KDV18");
    assert_eq!(again.code, "tax.code_taken");
    assert_eq!(again.field.as_deref(), Some("code"));
    Ok(())
}

#[tokio::test]
async fn a_rate_is_a_per_cent_for_selling_or_for_buying() -> Result<()> {
    let handle = ready().await?;
    for (value, side) in [("-1", "sale"), ("100.01", "sale")] {
        let refused = actions::create(&handle, rate("BAD", value, side))
            .await
            .expect_err("refused");
        assert_eq!(refused.code, "tax.rate_out_of_range", "{value}");
    }
    let refused = actions::create(&handle, rate("BAD", "20", "import"))
        .await
        .expect_err("refused");
    assert_eq!(refused.code, "tax.side_unknown");
    assert_eq!(refused.field.as_deref(), Some("side"));

    // Nought and a hundred are both rates: an exempt line, and a stamp.
    actions::create(&handle, rate("ZERO", "0", "sale")).await?;
    actions::create(&handle, rate("ALL", "100", "purchase")).await?;

    // And the database says the same, whoever writes.
    let raw = handle
        .conn()
        .query("CREATE tax SET code = 'RAW', name = 'Raw', rate = 101dec, side = 'sale'")
        .await?
        .check();
    assert!(raw.is_err(), "the database let in 101 per cent");
    let raw = handle
        .conn()
        .query("CREATE tax SET code = 'raw', name = 'Raw', rate = 1dec, side = 'sale'")
        .await?
        .check();
    assert!(raw.is_err(), "the database let in a code in small letters");
    Ok(())
}

/// A rate is what it was made as: the law changing a rate is a new row, so
/// every document priced at the old one still means the old one.
#[tokio::test]
async fn a_rate_s_per_cent_and_side_never_change() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, rate("KDV18", "18", "sale")).await?;
    for statement in [
        "UPDATE type::record('tax', $id) SET rate = 20dec, version = version + 1",
        "UPDATE type::record('tax', $id) SET side = 'purchase', version = version + 1",
    ] {
        let _ = handle
            .conn()
            .query(statement)
            .bind(("id", made.id.clone()))
            .await?
            .check();
    }
    let after = actions::get(&handle, &made.id).await?;
    assert_eq!(after.rate, per_cent("18"));
    assert_eq!(after.side, "sale");

    // What may change is the name, and nothing unmentioned moves with it.
    let renamed = actions::update(
        &handle,
        Change {
            id: made.id.clone(),
            version: after.version,
            name: Some("VAT 18% (until July 2023)".into()),
            declaration_tag: None,
        },
    )
    .await?;
    assert_eq!(renamed.name, "VAT 18% (until July 2023)");
    assert_eq!(renamed.rate, per_cent("18"));
    let empty = actions::update(
        &handle,
        Change {
            id: made.id.clone(),
            version: renamed.version,
            name: Some("  ".into()),
            declaration_tag: None,
        },
    )
    .await
    .expect_err("an empty name");
    assert_eq!(empty.code, "field.required");
    Ok(())
}

#[tokio::test]
async fn a_change_at_a_version_somebody_else_moved_is_refused() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, rate("KDV8", "8", "sale")).await?;
    actions::update(
        &handle,
        Change {
            id: made.id.clone(),
            version: made.version,
            name: Some("First".into()),
            declaration_tag: None,
        },
    )
    .await?;
    let late = actions::update(
        &handle,
        Change {
            id: made.id.clone(),
            version: made.version,
            name: Some("Second".into()),
            declaration_tag: None,
        },
    )
    .await
    .expect_err("stale");
    assert_eq!(late.code, "tax.stale");
    assert_eq!(late.field.as_deref(), Some("version"));
    let late = actions::archive(&handle, &made.id, made.version)
        .await
        .expect_err("stale");
    assert_eq!(late.code, "tax.stale");
    Ok(())
}

/// A declaration tag is a label of at most 40 characters. Empty clears it.
/// Left out, it stays. It is not a form box.
#[tokio::test]
async fn a_declaration_tag_is_a_label_and_a_long_one_is_refused() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(
        &handle,
        NewRecord {
            declaration_tag: Some("  satis-20  ".into()),
            ..rate("KDV18", "18", "sale")
        },
    )
    .await?;
    assert_eq!(made.declaration_tag.as_deref(), Some("satis-20"));
    let refused = actions::update(
        &handle,
        Change {
            id: made.id.clone(),
            version: made.version,
            name: None,
            declaration_tag: Some(Some("a".repeat(41))),
        },
    )
    .await
    .expect_err("41 characters");
    assert_eq!(refused.code, "tax.declaration_tag");
    let cleared = actions::update(
        &handle,
        Change {
            id: made.id.clone(),
            version: made.version,
            name: None,
            declaration_tag: Some(Some(String::new())),
        },
    )
    .await?;
    assert_eq!(cleared.declaration_tag, None);
    let kept = actions::update(
        &handle,
        Change {
            id: made.id,
            version: cleared.version,
            name: Some("VAT 18%".into()),
            declaration_tag: None,
        },
    )
    .await?;
    assert_eq!(kept.name, "VAT 18%");
    assert_eq!(kept.declaration_tag, None);
    Ok(())
}

/// Put away is not deleted: no new line is offered it, a document that used it
/// still finds it, and it comes back.
#[tokio::test]
async fn a_rate_put_away_is_kept_and_comes_back() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, rate("KDV18", "18", "sale")).await?;
    let away = actions::archive(&handle, &made.id, made.version).await?;
    assert!(away.archived);
    assert!(in_use(&handle, Filter::default()).await?.is_empty());
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/list.toml"))
        .expect("valid screen");
    let filter = screen
        .components
        .iter()
        .find(|c| c.properties.get("filters").and_then(|v| v.as_str()) == Some("table"))
        .expect("delivery value");
    let toggle = screen
        .components
        .iter()
        .find(|c| c.parent.as_ref() == Some(&filter.id))
        .expect("archive toggle");
    assert_eq!(toggle.properties["input"].as_str(), Some("flag"));
    let key = toggle.properties["field"].as_str().expect("input name");
    let filter: xlarge_module_tax::model::Filter =
        serde_json::from_value(serde_json::json!({(key):true})).expect("list filter");
    assert!(filter.include_archived);
    let everything = in_use(&handle, filter).await?;
    assert_eq!(everything, ["KDV18"]);
    let found = xlarge_module_tax::published::by_code(&handle, "KDV18")
        .await?
        .expect("still there");
    assert!(found.archived);
    assert_eq!(found.rate, per_cent("18"));

    let back = actions::restore(&handle, &made.id, away.version).await?;
    assert!(!back.archived);
    assert_eq!(in_use(&handle, Filter::default()).await?, ["KDV18"]);
    Ok(())
}

/// Setting a rate is the owner's and a manager's: every document priced after
/// it follows it. Everybody may read one.
#[test]
fn only_an_owner_or_a_manager_sets_a_rate() {
    use xlarge_platform::permission::allows;
    for role in [Role::Owner, Role::Manager] {
        assert!(allows(role, "tax.admin"), "{role}");
    }
    for role in [Role::Operator, Role::Accountant, Role::Staff] {
        assert!(!allows(role, "tax.admin"), "{role}");
    }
    for role in [
        Role::Owner,
        Role::Manager,
        Role::Operator,
        Role::Accountant,
        Role::Staff,
    ] {
        assert!(allows(role, "tax.read"), "{role}");
    }
}

/// A formula is the tax amount. A name the engine does not know, and a formula
/// that fails on its own, are refused when the rate is saved, with a named reason.
#[tokio::test]
async fn a_formula_is_kept_and_a_bad_one_is_refused() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(
        &handle,
        NewRecord {
            formula: Some("  base * rate / 100  ".into()),
            ..rate("OTV", "20", "sale")
        },
    )
    .await?;
    assert_eq!(made.formula.as_deref(), Some("base * rate / 100"));
    let found = xlarge_module_tax::published::by_code(&handle, "OTV")
        .await?
        .expect("the rate");
    assert_eq!(found.formula.as_deref(), Some("base * rate / 100"));

    let unknown = actions::create(
        &handle,
        NewRecord {
            formula: Some("base + partner".into()),
            ..rate("BAD", "20", "sale")
        },
    )
    .await
    .expect_err("a name the tax does not know");
    assert_eq!(unknown.code, "tax.formula_name");
    assert_eq!(unknown.field.as_deref(), Some("formula"));
    assert_eq!(
        unknown.params.get("name").map(String::as_str),
        Some("partner")
    );

    let measured = actions::create(
        &handle,
        NewRecord {
            formula: Some("weight * quantity + volume + category".into()),
            ..rate("WGT", "0", "sale")
        },
    )
    .await?;
    assert_eq!(
        measured.formula.as_deref(),
        Some("weight * quantity + volume + category")
    );

    let broken = actions::create(
        &handle,
        NewRecord {
            formula: Some("1 / 0".into()),
            ..rate("ZERO", "20", "sale")
        },
    )
    .await
    .expect_err("division by zero");
    assert_eq!(broken.code, "formula.division_by_zero");
    assert_eq!(broken.field.as_deref(), Some("formula"));

    let syntax = actions::create(
        &handle,
        NewRecord {
            formula: Some("base +".into()),
            ..rate("SYN", "20", "sale")
        },
    )
    .await
    .expect_err("not a formula");
    assert_eq!(syntax.code, "formula.syntax");
    Ok(())
}

/// A name is capped the way a code is: long enough to say what a document
/// prints, and not an unbounded string.
#[tokio::test]
async fn a_name_is_at_most_120_characters() -> Result<()> {
    let handle = ready().await?;
    let mut long = rate("LONG", "18", "sale");
    long.name = "a".repeat(121);
    let refused = actions::create(&handle, long)
        .await
        .expect_err("a name past 120");
    assert_eq!(refused.code, "tax.name");
    assert_eq!(refused.field.as_deref(), Some("name"));

    let mut fitting = rate("EDGE", "18", "sale");
    fitting.name = "b".repeat(120);
    let made = actions::create(&handle, fitting).await?;
    assert_eq!(made.name.chars().count(), 120);

    let renamed = actions::update(
        &handle,
        Change {
            id: made.id.clone(),
            version: made.version,
            name: Some("c".repeat(121)),
            declaration_tag: None,
        },
    )
    .await
    .expect_err("a rename past 120");
    assert_eq!(renamed.code, "tax.name");
    assert_eq!(renamed.field.as_deref(), Some("name"));
    let still = actions::get(&handle, &made.id).await?;
    assert_eq!(still.name.chars().count(), 120);
    assert_eq!(still.version, made.version);

    let raw = handle
        .conn()
        .query("CREATE tax SET code = 'RAWLONG', name = $name, rate = 1dec, side = 'sale'")
        .bind(("name", "d".repeat(121)))
        .await?
        .check();
    assert!(raw.is_err(), "the database let in a name past 120");
    Ok(())
}

/// Archive is the way a rate is put away. A delete, from any path, is refused
/// and the row stays.
#[tokio::test]
async fn a_rate_is_never_deleted() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, rate("KDV18", "18", "sale")).await?;
    let Err(refused) = handle
        .guarded("DELETE type::record('tax', $id)")
        .bind("id", made.id.clone())
        .run()
        .await
    else {
        panic!("deleted");
    };
    assert_eq!(refused.code, "tax.kept");
    let still = actions::get(&handle, &made.id).await?;
    assert_eq!(still.code, "KDV18");
    assert_eq!(still.rate, per_cent("18"));
    assert_eq!(still.version, made.version);
    Ok(())
}

// The module seed, not the action behind it: a workspace with no chosen
// country still gets the Turkish rates on its first grant, and only then.
#[tokio::test]
async fn the_module_seed_sows_the_turkish_rates_once() -> Result<()> {
    let handle = ready().await?;
    assert_eq!(xlarge_module_tax::seed(&handle).await?, Some(8));
    assert_eq!(xlarge_module_tax::seed(&handle).await?, None);
    assert_eq!(in_use(&handle, Filter::default()).await?.len(), 8);
    Ok(())
}

// A second pass over the same `extends.surql` changes nothing and says so;
// the first pass applied it.
#[tokio::test]
async fn the_extends_schema_is_applied_once() -> Result<()> {
    let handle = ready().await?;
    assert!(xlarge_module_tax::extend(&handle).await?);
    assert!(!xlarge_module_tax::extend(&handle).await?);
    Ok(())
}

// Three dictionaries, compiled in; an unknown language is English rather than
// an empty or invented one.
#[test]
fn a_language_gets_its_own_dictionary_and_an_unknown_one_gets_english() {
    assert_eq!(xlarge_module_tax::dictionary("en"), xlarge_module_tax::EN);
    assert_eq!(xlarge_module_tax::dictionary("tr"), xlarge_module_tax::TR);
    assert_eq!(xlarge_module_tax::dictionary("de"), xlarge_module_tax::DE);
    assert_eq!(xlarge_module_tax::dictionary("fr"), xlarge_module_tax::EN);
    assert!(!xlarge_module_tax::dictionary("tr").is_empty());
}

// The tag's cap is forty characters, and forty is still a tag: only the
// forty-first is refused.
#[test]
fn a_declaration_tag_of_forty_characters_is_kept() {
    let forty = "a".repeat(40);
    assert_eq!(actions::tidy_tag(&forty).expect("forty"), Some(forty));
    let long = actions::tidy_tag(&"a".repeat(41)).expect_err("forty-one");
    assert_eq!(long.code, "tax.declaration_tag");
}

// Only a duplicate of `tax_code` is the code-taken refusal. A duplicate of
// another unique index, or an error that merely names the index, passes
// through as it came.
#[tokio::test]
async fn only_a_tax_code_duplicate_is_the_code_taken() -> Result<()> {
    let handle = ready().await?;
    handle
        .conn()
        .query("DEFINE INDEX probe_name ON tax FIELDS name UNIQUE")
        .await?
        .check()?;
    actions::create(
        &handle,
        NewRecord {
            name: "Same name".into(),
            ..rate("FIRST", "20", "sale")
        },
    )
    .await?;
    let other = actions::create(
        &handle,
        NewRecord {
            name: "Same name".into(),
            ..rate("SECOND", "20", "sale")
        },
    )
    .await
    .expect_err("a duplicate name");
    assert_eq!(other.code, "db.duplicate");
    assert_eq!(
        other.params.get("index").map(String::as_str),
        Some("probe_name")
    );

    handle
        .conn()
        .query(r#"DEFINE EVENT probe_other ON TABLE tax WHEN $after.code = 'TAGGED' THEN { THROW '{"code":"tax.other","params":{"index":"tax_code"}}' };"#)
        .await?
        .check()?;
    let other = actions::create(&handle, rate("TAGGED", "20", "sale"))
        .await
        .expect_err("an event's own refusal");
    assert_eq!(other.code, "tax.other");
    assert_eq!(
        other.params.get("index").map(String::as_str),
        Some("tax_code")
    );
    Ok(())
}

// The action answer is the rate itself on the wire, not an empty value: a
// screen calling tax.get reads its code and side.
#[tokio::test]
async fn an_action_answer_reaches_the_wire() -> Result<()> {
    let db = Db::in_memory().await?;
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_module_tax::migrate(&handle).await?;
    let made = actions::create(&handle, rate("KDV20", "20", "sale")).await?;
    let ctx = xlarge_platform::context::Ctx::system(
        &db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
    )
    .await?;
    let definition = actions::definitions()
        .into_iter()
        .find(|definition| definition.name == "tax.get")
        .expect("tax.get");
    let answer = (definition.handler)(ctx, serde_json::json!({ "id": made.id })).await?;
    assert_eq!(answer["code"], "KDV20");
    assert_eq!(answer["side"], "sale");
    assert_eq!(answer["archived"], false);
    Ok(())
}

// A published rate is found by its id, and an id that is not a rate is absent
// rather than a refusal.
#[tokio::test]
async fn a_published_rate_is_found_by_its_id() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, rate("KDV20", "20", "sale")).await?;
    let found = xlarge_module_tax::published::by_id(&handle, &made.id)
        .await?
        .expect("the rate");
    assert_eq!(found.code, "KDV20");
    assert_eq!(found.rate, per_cent("20"));
    assert_eq!(
        xlarge_module_tax::published::by_id(&handle, "tax:nope").await?,
        None
    );
    Ok(())
}

// A receipt read finds the buying rate at its per cent, never the selling one
// at the same per cent.
#[tokio::test]
async fn a_purchase_receipt_finds_the_buying_rate_at_its_per_cent() -> Result<()> {
    let handle = ready().await?;
    actions::create(&handle, rate("BUY20", "20", "purchase")).await?;
    actions::create(&handle, rate("SELL20", "20", "sale")).await?;
    let found = xlarge_module_tax::published::for_purchase_at(&handle, per_cent("20"))
        .await?
        .expect("the purchase rate");
    assert_eq!(found.code, "BUY20");
    assert_eq!(found.side, "purchase");
    assert_eq!(
        xlarge_module_tax::published::for_purchase_at(&handle, per_cent("7")).await?,
        None
    );
    Ok(())
}

// A load names a per cent, not a code: it finds the first selling rate by code
// in use at that per cent. A put-away rate and a buying rate are not it.
#[tokio::test]
async fn a_load_finds_the_first_selling_rate_at_its_per_cent() -> Result<()> {
    let handle = ready().await?;
    let away = actions::create(&handle, rate("A00", "20", "sale")).await?;
    actions::archive(&handle, &away.id, away.version).await?;
    actions::create(&handle, rate("S20", "20", "sale")).await?;
    actions::create(&handle, rate("S21", "20", "sale")).await?;
    actions::create(&handle, rate("BUY20", "20", "purchase")).await?;
    let found = xlarge_module_tax::published::for_sale_at(&handle, per_cent("20"))
        .await?
        .expect("the selling rate");
    assert_eq!(found.code, "S20");
    assert_eq!(found.side, "sale");
    assert!(!found.archived);
    assert_eq!(
        xlarge_module_tax::published::for_sale_at(&handle, per_cent("7")).await?,
        None
    );
    Ok(())
}

// A country package sows the same eight rates and counts them; a second call
// adds nothing.
#[tokio::test]
async fn the_published_seed_sows_eight_rates_once() -> Result<()> {
    let handle = ready().await?;
    assert_eq!(xlarge_module_tax::published::seed_rates(&handle).await?, 8);
    assert_eq!(xlarge_module_tax::published::seed_rates(&handle).await?, 0);
    assert_eq!(in_use(&handle, Filter::default()).await?.len(), 8);
    Ok(())
}
