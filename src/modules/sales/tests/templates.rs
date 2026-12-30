//! A quote template fills a draft, and an optional line stays out of the total
//! until the seller or the customer adds it (spec 178, A30). The order copied
//! from the quote carries only the lines that count.

use rust_decimal::Decimal;
use xlarge_module_sales::actions;
use xlarge_module_sales::model::{At, ById, NewLine, NewQuote, Quote};
use xlarge_module_sales::orders;
use xlarge_module_sales::templates::{self, ApplyTemplate, NewTemplate, NewTemplateLine};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    ctx: Ctx,
    handle: Handle,
    customer: String,
}

fn make_order_shown(quote: &Quote) -> bool {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/quote.toml"))
        .expect("valid screen");
    let button = screen
        .components
        .iter()
        .find(|c| c.id == "make_order")
        .expect("matching component");
    serde_json::json!({"quote":quote})
        .pointer(button.properties["when"].as_str().expect("text value"))
        .expect("text value")
        .as_bool()
        .expect("text value")
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_sales::actions::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "manager@example.com".into(),
            name: "Manager".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:product_visit SET product = product:visit,
                 price = 800dec, vat = 'KDV20';",
        )
        .await?
        .check()?;
    Ok(World {
        ctx,
        handle,
        customer,
    })
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn at(quote: &Quote) -> At {
    At {
        id: quote.row.id.clone(),
        version: quote.row.version,
    }
}

fn line_at(quote: &Quote, description: &str) -> At {
    let line = quote
        .lines
        .iter()
        .find(|line| line.row.description == description)
        .unwrap_or_else(|| panic!("no line {description}"));
    At {
        id: line.row.id.clone(),
        version: line.row.version,
    }
}

async fn a_template(world: &World, name: &str) -> Result<templates::Template> {
    let template = templates::create(
        &world.ctx,
        NewTemplate {
            name: name.into(),
            note: Some("Hold for a fortnight.".into()),
            validity_days: Some(14),
            prepayment_percent: None,
        },
    )
    .await?;
    templates::add_line(
        &world.ctx,
        NewTemplateLine {
            id: template.id.clone(),
            panel: None,
            product: Some("VISIT".into()),
            description: Some("Sampling visit".into()),
            qty: Decimal::ONE,
            unit: None,
            unit_price: Some(d("800")),
            discount: None,
            vat_code: Some("KDV20".into()),
            optional: false,
        },
    )
    .await?;
    templates::add_line(
        &world.ctx,
        NewTemplateLine {
            id: template.id.clone(),
            panel: None,
            product: None,
            description: Some("Weekend cover".into()),
            qty: Decimal::ONE,
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
            optional: true,
        },
    )
    .await?;
    Ok(template)
}

async fn empty_quote(world: &World) -> Result<Quote> {
    actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await
}

async fn filled(world: &World, template: &templates::Template) -> Result<Quote> {
    let quote = empty_quote(world).await?;
    templates::apply(
        &world.ctx,
        ApplyTemplate {
            id: quote.row.id,
            version: quote.row.version,
            template: template.id.clone(),
        },
    )
    .await
}

fn descriptions(quote: &Quote) -> Vec<&str> {
    quote
        .lines
        .iter()
        .map(|line| line.row.description.as_str())
        .collect()
}

/// A template fills a draft. The optional line is on the quote and out of the
/// total until the seller adds it; a revision keeps that choice.
#[tokio::test]
async fn a_template_fills_a_draft_and_an_optional_line_waits_to_be_added() -> Result<()> {
    let world = ready().await?;
    let template = a_template(&world, "Visit").await?;
    // A name is a label: a second template may use it.
    let _again = a_template(&world, "Visit").await?;

    let quote = filled(&world, &template).await?;
    assert_eq!(quote.row.note.as_deref(), Some("Hold for a fortnight."));
    assert_eq!(quote.row.valid_until.as_deref(), Some("2026-10-14"));
    assert_eq!(descriptions(&quote), ["Sampling visit", "Weekend cover"]);
    let optional = quote
        .lines
        .iter()
        .find(|line| line.row.description == "Weekend cover")
        .expect("the optional line");
    assert!(optional.row.optional);
    assert!(!optional.row.included);
    assert_eq!(quote.gross, d("960.00"));
    let version_before = optional.row.version;

    let added = actions::include_line(&world.ctx, line_at(&quote, "Weekend cover")).await?;
    assert_eq!(added.gross, d("1080.00"));
    let kept = added
        .lines
        .iter()
        .find(|line| line.row.description == "Weekend cover")
        .expect("still shown");
    assert!(kept.row.included);
    assert_eq!(kept.row.version, version_before);
    let again = actions::include_line(&world.ctx, line_at(&added, "Weekend cover")).await?;
    assert_eq!(again.gross, d("1080.00"));
    assert_eq!(
        again
            .lines
            .iter()
            .find(|line| line.row.description == "Weekend cover")
            .expect("still shown")
            .row
            .version,
        version_before
    );

    let required = line_at(&quote, "Sampling visit");
    let refused = actions::include_line(&world.ctx, required)
        .await
        .expect_err("a required line is already in the total");
    assert_eq!(refused.code, "sales.line_not_optional");

    let sent = actions::send(&world.ctx, at(&again)).await?;
    let raw = world
        .handle
        .conn()
        .query("UPDATE type::record('quote_line', $line) SET qty = 9dec, version = version + 1")
        .bind(("line", line_at(&sent, "Sampling visit").id))
        .await?
        .check();
    assert!(raw.is_err(), "a sent line's quantity changed: {raw:?}");

    let revised = actions::revise(&world.ctx, at(&sent)).await?;
    assert!(revised.draft);
    assert_eq!(revised.gross, d("1080.00"));
    assert!(
        revised
            .lines
            .iter()
            .any(|line| line.row.description == "Weekend cover" && line.row.included)
    );
    Ok(())
}

/// The order carries the required line, and the optional one only once the
/// customer has added it.
#[tokio::test]
async fn the_order_carries_only_the_lines_that_were_added() -> Result<()> {
    let world = ready().await?;
    let template = a_template(&world, "Visit").await?;

    let left_out = filled(&world, &template).await?;
    let left_out = actions::send(&world.ctx, at(&left_out)).await?;
    let left_out = actions::accept(&world.ctx, at(&left_out)).await?;
    let order = orders::from_quote(
        &world.ctx,
        ById {
            id: left_out.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(
        order
            .lines
            .iter()
            .map(|line| line.row.description.as_str())
            .collect::<Vec<_>>(),
        ["Sampling visit"]
    );
    assert_eq!(order.gross, d("960.00"));

    let choice = world
        .handle
        .conn()
        .query(
            "CREATE quote_line_choice SET
                 line = type::record('quote_line', $line),
                 quote = type::record('quote', $quote),
                 added_by = 'late'",
        )
        .bind(("line", line_at(&left_out, "Weekend cover").id))
        .bind(("quote", left_out.row.id.clone()))
        .await?
        .check();
    assert!(
        choice.is_err(),
        "an accepted quote still took a choice: {choice:?}"
    );
    let message = choice.expect_err("refused").to_string();
    assert!(message.contains("sales.quote_not_open"), "{message}");

    let taken = filled(&world, &template).await?;
    let hidden = xlarge_module_sales::published::include_for_customer(
        &world.ctx,
        &world.customer,
        &line_at(&taken, "Weekend cover").id,
    )
    .await
    .expect_err("a draft is not the customer's");
    assert_eq!(hidden.code, "sales.no_such_quote");

    let taken = actions::send(&world.ctx, at(&taken)).await?;
    let required = xlarge_module_sales::published::include_for_customer(
        &world.ctx,
        &world.customer,
        &line_at(&taken, "Sampling visit").id,
    )
    .await
    .expect_err("already in the total");
    assert_eq!(required.code, "sales.line_not_optional");
    let taken_view = xlarge_module_sales::published::include_for_customer(
        &world.ctx,
        &world.customer,
        &line_at(&taken, "Weekend cover").id,
    )
    .await?;
    assert_eq!(taken_view.gross, d("1080.00"));
    let taken = actions::accept(&world.ctx, at(&taken)).await?;
    assert!(make_order_shown(&taken));
    let order = orders::from_quote(&world.ctx, ById { id: taken.row.id }).await?;
    assert_eq!(order.lines.len(), 2);
    assert_eq!(order.gross, d("1080.00"));
    Ok(())
}

/// A quote whose every line is optional and unadded has nothing to order, and
/// the refused copy leaves no order behind.
#[tokio::test]
async fn a_quote_with_nothing_added_orders_nothing() -> Result<()> {
    let world = ready().await?;
    let template = templates::create(
        &world.ctx,
        NewTemplate {
            name: "Only optional".into(),
            note: None,
            validity_days: None,
            prepayment_percent: None,
        },
    )
    .await?;
    templates::add_line(
        &world.ctx,
        NewTemplateLine {
            id: template.id.clone(),
            panel: None,
            product: None,
            description: Some("Weekend cover".into()),
            qty: Decimal::ONE,
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
            optional: true,
        },
    )
    .await?;
    let quote = filled(&world, &template).await?;
    assert_eq!(quote.gross, d("0.00"));
    assert_eq!(quote.lines.len(), 1);
    let quote = actions::send(&world.ctx, at(&quote)).await?;
    let quote = actions::accept(&world.ctx, at(&quote)).await?;
    assert!(!make_order_shown(&quote));
    let refused = orders::from_quote(
        &world.ctx,
        ById {
            id: quote.row.id.clone(),
        },
    )
    .await
    .expect_err("nothing in the total");
    assert_eq!(refused.code, "sales.nothing_to_order");
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM sales_order
             WHERE quote = type::record('quote', $quote)",
        )
        .bind(("quote", quote.row.id))
        .await?;
    let left: Vec<String> = response.take(0)?;
    assert!(left.is_empty(), "the refused order stayed: {left:?}");
    Ok(())
}

/// A note and a validity already on the quote stay. The template's lines are
/// appended after the ones the quote already has. A direct choice on a
/// required line is refused.
#[tokio::test]
async fn a_template_appends_and_leaves_a_note_already_written() -> Result<()> {
    let world = ready().await?;
    let template = a_template(&world, "Visit").await?;
    let quote = actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: Some("2026-12-01".into()),
            note: Some("Already written.".into()),
            prepayment_percent: None,
        },
    )
    .await?;
    let quote = actions::add_line(
        &world.ctx,
        NewLine {
            id: quote.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("Opening line".into()),
            qty: Decimal::ONE,
            unit: None,
            unit_price: Some(d("50")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let quote = actions::get(&world.handle, &quote.line.row.quote).await?;
    let quote = templates::apply(
        &world.ctx,
        ApplyTemplate {
            id: quote.row.id.clone(),
            version: quote.row.version,
            template: template.id,
        },
    )
    .await?;
    assert_eq!(quote.row.note.as_deref(), Some("Already written."));
    assert_eq!(quote.row.valid_until.as_deref(), Some("2026-12-01"));
    assert_eq!(
        quote
            .lines
            .iter()
            .map(|line| line.row.position)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(quote.lines[0].row.description, "Opening line");
    assert_eq!(quote.gross, d("1020.00"));

    let required = line_at(&quote, "Sampling visit").id;
    let raw = world
        .handle
        .conn()
        .query(
            "CREATE quote_line_choice SET
                 line = type::record('quote_line', $line),
                 quote = type::record('quote', $quote),
                 added_by = 'manager'",
        )
        .bind(("line", required))
        .bind(("quote", quote.row.id.clone()))
        .await?
        .check();
    let message = raw.expect_err("not optional").to_string();
    assert!(message.contains("sales.line_not_optional"), "{message}");

    let empty = templates::create(
        &world.ctx,
        NewTemplate {
            name: " ".into(),
            note: None,
            validity_days: None,
            prepayment_percent: None,
        },
    )
    .await
    .expect_err("no name");
    assert_eq!(empty.code, "field.required");
    let negative = templates::create(
        &world.ctx,
        NewTemplate {
            name: "Soon".into(),
            note: None,
            validity_days: Some(-1),
            prepayment_percent: None,
        },
    )
    .await
    .expect_err("negative days");
    assert_eq!(negative.code, "sales.validity_days");
    Ok(())
}
