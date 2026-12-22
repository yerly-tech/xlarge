//! Partner levels (spec 191, round 3). The most specific price wins, and the
//! public page lists only the customers the workspace marked public.

use rust_decimal::Decimal;
use xlarge_module_sales::levels::{self, CustomerLevelChange, PartnerLevelChange, PriceListChange};
use xlarge_module_sales::model::{NewLine, NewQuote};
use xlarge_module_sales::prices::{self, PriceRuleChange};
use xlarge_platform::error::Result;

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn rule(sequence: i64, amount: &str) -> PriceRuleChange {
    PriceRuleChange {
        id: None,
        version: None,
        sequence,
        product: Some("VISIT".into()),
        partner: None,
        partner_tag: None,
        price_list: None,
        min_qty: None,
        valid_from: None,
        valid_to: None,
        basis: "fixed".into(),
        amount: d(amount),
        min_margin_kurus: None,
        archived: false,
    }
}

fn line_on(id: &str) -> NewLine {
    NewLine {
        id: id.into(),
        version: None,
        panel: None,
        product: Some("VISIT".into()),
        variant: None,
        description: None,
        qty: Decimal::ONE,
        unit: None,
        unit_price: None,
        discount: None,
        vat_code: None,
    }
}

async fn kurus_of_line(world: &rules::World, partner: &str) -> Result<i64> {
    let quote = xlarge_module_sales::actions::create(
        &world.ctx,
        NewQuote {
            partner: partner.into(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let added = xlarge_module_sales::actions::add_line(&world.ctx, line_on(&quote.row.id)).await?;
    xlarge_module_sales::cost::kurus_of(added.line.row.unit_price, 2)
}

#[tokio::test]
async fn a_customers_level_is_the_price_and_the_public_page_groups_by_level() -> Result<()> {
    let world = rules::ready().await?;
    xlarge_module_sales::migrate(&world.handle).await?;

    let gold_list = levels::save_price_list(
        &world.ctx,
        PriceListChange {
            id: None,
            version: None,
            name: "Gold list".into(),
        },
    )
    .await?;
    let empty_list = levels::save_price_list(
        &world.ctx,
        PriceListChange {
            id: None,
            version: None,
            name: "Empty list".into(),
        },
    )
    .await?;
    let gold = levels::save_partner_level(
        &world.ctx,
        PartnerLevelChange {
            id: None,
            version: None,
            name: "Gold".into(),
            price_list: gold_list.id.clone(),
            sequence: 1,
        },
    )
    .await?;
    let silver = levels::save_partner_level(
        &world.ctx,
        PartnerLevelChange {
            id: None,
            version: None,
            name: "Silver".into(),
            price_list: empty_list.id.clone(),
            sequence: 2,
        },
    )
    .await?;

    prices::set(&world.ctx, rule(10, "10")).await?;
    let mut on_gold = rule(20, "7");
    on_gold.price_list = Some(gold_list.id.clone());
    prices::set(&world.ctx, on_gold).await?;
    let mut bulk = rule(1, "2");
    bulk.price_list = Some(gold_list.id.clone());
    bulk.min_qty = Some(d("5"));
    prices::set(&world.ctx, bulk).await?;
    let mut unmet = rule(1, "1");
    unmet.price_list = Some(empty_list.id.clone());
    unmet.min_qty = Some(d("100"));
    prices::set(&world.ctx, unmet).await?;

    let partner = |name: &str, kind: &str| {
        serde_json::from_value(serde_json::json!({ "name": name, "kind": kind }))
            .expect("a partner")
    };
    let hidden =
        xlarge_module_partners::actions::create(&world.handle, partner("Hidden Co", "customer"))
            .await?
            .id;
    let plain =
        xlarge_module_partners::actions::create(&world.handle, partner("Plain Co", "customer"))
            .await?
            .id;
    let shown =
        xlarge_module_partners::actions::create(&world.handle, partner("Silver Co", "customer"))
            .await?
            .id;
    let supplier =
        xlarge_module_partners::actions::create(&world.handle, partner("Reagent", "supplier"))
            .await?
            .id;

    levels::set_customer_level(
        &world.ctx,
        CustomerLevelChange {
            partner: world.customer.clone(),
            level: gold.id.clone(),
            public: true,
            version: None,
        },
    )
    .await?;
    levels::set_customer_level(
        &world.ctx,
        CustomerLevelChange {
            partner: hidden.clone(),
            level: gold.id.clone(),
            public: false,
            version: None,
        },
    )
    .await?;
    levels::set_customer_level(
        &world.ctx,
        CustomerLevelChange {
            partner: shown.clone(),
            level: silver.id.clone(),
            public: true,
            version: None,
        },
    )
    .await?;

    let visit = xlarge_module_products::published::by_sku(&world.handle, "VISIT")
        .await?
        .expect("the visit")
        .id;
    let one = prices::for_sale(
        &world.ctx,
        &visit,
        Some(&world.customer),
        d("1"),
        Some(d("800")),
    )
    .await?;
    assert_eq!(
        xlarge_module_sales::cost::kurus_of(one.expect("the level price"), 2)?,
        700
    );
    let five = prices::for_sale(
        &world.ctx,
        &visit,
        Some(&world.customer),
        d("5"),
        Some(d("800")),
    )
    .await?;
    assert_eq!(
        xlarge_module_sales::cost::kurus_of(five.expect("the quantity break"), 2)?,
        200
    );
    assert_eq!(kurus_of_line(&world, &world.customer).await?, 700);
    let open = prices::for_sale(&world.ctx, &visit, Some(&plain), d("1"), Some(d("800"))).await?;
    assert_eq!(
        xlarge_module_sales::cost::kurus_of(open.expect("the default list"), 2)?,
        1_000
    );
    assert_eq!(kurus_of_line(&world, &plain).await?, 1_000);

    let mut named = rule(50, "4");
    named.partner = Some(world.customer.clone());
    prices::set(&world.ctx, named).await?;
    let own = prices::for_sale(
        &world.ctx,
        &visit,
        Some(&world.customer),
        d("1"),
        Some(d("800")),
    )
    .await?;
    assert_eq!(
        xlarge_module_sales::cost::kurus_of(own.expect("the customer's own rule"), 2)?,
        400
    );

    let missed = prices::for_sale(&world.ctx, &visit, Some(&shown), d("1"), Some(d("800"))).await?;
    assert_eq!(missed, None, "a level list does not fall through");
    assert_eq!(kurus_of_line(&world, &shown).await?, 80_000);

    let groups = levels::partner_groups(&world.handle).await?;
    assert_eq!(
        groups
            .iter()
            .map(|group| group.name.as_str())
            .collect::<Vec<_>>(),
        ["Gold", "Silver"]
    );
    let gold_names: Vec<&str> = groups[0]
        .partners
        .iter()
        .map(|row| row.name.as_str())
        .collect();
    assert_eq!(gold_names, ["Deniz Su"]);
    assert_eq!(groups[1].partners[0].name, "Silver Co");
    let html = levels::groups_html("Partners by level", &groups);
    assert!(html.contains("<h2>Partners by level</h2>"));
    assert!(html.contains("<h3>Gold</h3>"));
    assert!(html.contains("Deniz Su"));
    assert!(html.contains("<h3>Silver</h3>"));
    assert!(!html.contains("Hidden Co"));
    assert!(!html.contains("Plain Co"));

    let stale = levels::save_price_list(
        &world.ctx,
        PriceListChange {
            id: Some(gold_list.id.clone()),
            version: Some(9),
            name: "Renamed".into(),
        },
    )
    .await;
    assert_eq!(stale.expect_err("an old version").code, "sales.stale");
    let blank = levels::save_price_list(
        &world.ctx,
        PriceListChange {
            id: None,
            version: None,
            name: "  ".into(),
        },
    )
    .await;
    assert_eq!(blank.expect_err("no name").code, "sales.price_list_name");
    let refused = levels::set_customer_level(
        &world.ctx,
        CustomerLevelChange {
            partner: supplier,
            level: gold.id,
            public: true,
            version: None,
        },
    )
    .await;
    assert_eq!(
        refused.expect_err("not a customer").code,
        "sales.not_a_customer"
    );
    let gone = world
        .handle
        .conn()
        .query("DELETE sale_price_list")
        .await?
        .check();
    assert!(gone.is_err(), "a price list is kept");
    Ok(())
}
