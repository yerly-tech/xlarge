//! A combo's price is spread over the chosen lines, remainder on the last (spec 178).

use rust_decimal::Decimal;
use xlarge_module_products::combos::{ComboDraft, GroupDraft};
use xlarge_module_products::model::NewRecord;
use xlarge_module_sales::combos::{self, AddCombo};
use xlarge_module_sales::cost::kurus_of;
use xlarge_module_sales::model::{NewQuote, SettingPrice};
use xlarge_module_sales::orders::NewOrder;
use xlarge_module_sales::prices::{self, PriceRuleChange};
use xlarge_platform::error::Result;

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn kurus(price: Decimal) -> i64 {
    kurus_of(price, 2).expect("a price in hundredths")
}

async fn product(world: &rules::World, sku: &str) -> Result<xlarge_module_products::model::Record> {
    xlarge_module_products::actions::create(
        &world.handle,
        NewRecord {
            sku: sku.into(),
            name: sku.into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: None,
        },
    )
    .await
}

#[tokio::test]
async fn a_combo_price_is_spread_over_the_quote_and_the_order() -> Result<()> {
    let world = rules::ready().await?;
    let meal = product(&world, "MEAL").await?;
    let cola = product(&world, "COLA").await?;
    let tea = product(&world, "TEA").await?;
    let fries = product(&world, "FRIES").await?;
    let cake = product(&world, "CAKE").await?;
    xlarge_module_sales::actions::set_price(
        &world.ctx,
        SettingPrice {
            id: format!("product:{}", meal.id),
            version: None,
            price: Some(Some(d("10.00"))),
            vat: Some(Some("KDV20".into())),
        },
    )
    .await?;
    let saved = xlarge_module_products::combos::set(
        &world.handle,
        ComboDraft {
            product: meal.id.clone(),
            version: meal.version,
            groups: vec![
                GroupDraft {
                    name: "Drink".into(),
                    pick: Some(1),
                    products: vec![cola.id.clone(), tea.id.clone()],
                },
                GroupDraft {
                    name: "Side".into(),
                    pick: Some(1),
                    products: vec![fries.id.clone()],
                },
                GroupDraft {
                    name: "Sweet".into(),
                    pick: Some(1),
                    products: vec![cake.id.clone()],
                },
            ],
        },
    )
    .await?;
    let choices = |drink: &str| {
        vec![
            xlarge_module_products::published::ComboPick {
                group: saved.groups[0].id.clone(),
                products: vec![drink.into()],
            },
            xlarge_module_products::published::ComboPick {
                group: saved.groups[1].id.clone(),
                products: vec![fries.id.clone()],
            },
            xlarge_module_products::published::ComboPick {
                group: saved.groups[2].id.clone(),
                products: vec![cake.id.clone()],
            },
        ]
    };

    let quote = xlarge_module_sales::actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let quoted = combos::add_quote(
        &world.ctx,
        AddCombo {
            id: quote.row.id.clone(),
            combo: meal.id.clone(),
            choices: choices(&cola.id),
        },
    )
    .await?;
    let shares: Vec<i64> = quoted
        .lines
        .iter()
        .map(|line| kurus(line.row.unit_price))
        .collect();
    assert_eq!(shares, vec![333, 333, 334]);
    assert_eq!(quoted.lines[0].row.product.as_deref(), Some("COLA"));

    let order = xlarge_module_sales::orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let ordered = combos::add_order(
        &world.ctx,
        AddCombo {
            id: order.row.id,
            combo: "meal".into(),
            choices: choices(&tea.id),
        },
    )
    .await?;
    let shares: Vec<i64> = ordered
        .lines
        .iter()
        .map(|line| kurus(line.row.unit_price))
        .collect();
    assert_eq!(shares, vec![333, 333, 334]);
    assert_eq!(ordered.lines[0].row.product.as_deref(), Some("TEA"));

    let foreign = xlarge_module_sales::actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: Some("USD".into()),
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let refused = combos::add_quote(
        &world.ctx,
        AddCombo {
            id: foreign.row.id,
            combo: meal.id.clone(),
            choices: choices(&cola.id),
        },
    )
    .await;
    assert_eq!(
        refused.expect_err("a foreign quote has no list").code,
        "sales.price_required"
    );

    prices::set(
        &world.ctx,
        PriceRuleChange {
            id: None,
            version: None,
            sequence: 1,
            product: Some(meal.id.clone()),
            partner: None,
            partner_tag: None,
            price_list: None,
            min_qty: None,
            valid_from: None,
            valid_to: None,
            basis: "list".into(),
            amount: d("50"),
            min_margin_kurus: None,
            archived: false,
        },
    )
    .await?;
    let halved = xlarge_module_sales::actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let halved = combos::add_quote(
        &world.ctx,
        AddCombo {
            id: halved.row.id,
            combo: meal.id,
            choices: choices(&cola.id),
        },
    )
    .await?;
    let shares: Vec<i64> = halved
        .lines
        .iter()
        .map(|line| kurus(line.row.unit_price))
        .collect();
    assert_eq!(shares, vec![166, 166, 168]);
    Ok(())
}

/// A combo that cannot be found is named in the refusal (upstream issue 43).
#[tokio::test]
async fn a_missing_combo_is_named_in_the_refusal() -> Result<()> {
    let world = rules::ready().await?;
    let quote = xlarge_module_sales::actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let refused = combos::add_quote(
        &world.ctx,
        AddCombo {
            id: quote.row.id,
            combo: "GONE-COMBO".into(),
            choices: vec![],
        },
    )
    .await
    .expect_err("no such combo");
    assert_eq!(refused.code, "sales.no_such_product");
    assert_eq!(refused.params["product"], "GONE-COMBO");
    Ok(())
}
