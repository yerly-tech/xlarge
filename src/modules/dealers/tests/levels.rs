//! A customer who is a dealer and also has a partner level is priced from the
//! partner level's list. The dealer discount stays on the dealers catalog.

use rust_decimal::Decimal;
use xlarge_module_dealers::cards;
use xlarge_module_dealers::model::{NewDealer, TierChange};
use xlarge_module_sales::levels::{self, CustomerLevelChange, PartnerLevelChange, PriceListChange};
use xlarge_module_sales::prices::{self, PriceRuleChange};
use xlarge_platform::error::Result;

use super::rules::{self, d};

fn rule(product: &str, sequence: i64, amount: &str, price_list: Option<String>) -> PriceRuleChange {
    PriceRuleChange {
        id: None,
        version: None,
        sequence,
        product: Some(product.into()),
        partner: None,
        partner_tag: None,
        price_list,
        min_qty: None,
        valid_from: None,
        valid_to: None,
        basis: "fixed".into(),
        amount: d(amount),
        min_margin_kurus: None,
        archived: false,
    }
}

#[tokio::test]
async fn a_dealer_who_also_has_a_partner_level_pays_the_partner_list() -> Result<()> {
    let world = rules::ready().await?;
    let paper = xlarge_module_products::published::by_sku(&world.handle, "PAPER")
        .await?
        .expect("the paper")
        .id;
    cards::set_tier(
        &world.handle,
        TierChange {
            id: "gold".into(),
            discount: d("50"),
            version: 0,
        },
    )
    .await?;
    cards::mark(
        &world.owner,
        NewDealer {
            partner: world.partner.clone(),
            tier: Some("gold".into()),
            territory: Some("Ege".into()),
            credit_limit: None,
            note: None,
            listed: false,
        },
    )
    .await?;
    prices::set(&world.owner, rule(&paper, 10, "10", None)).await?;

    let before = prices::for_sale(
        &world.owner,
        &paper,
        Some(&world.partner),
        Decimal::ONE,
        Some(d("100")),
    )
    .await?;
    let discount = cards::discount_of(&world.handle, "gold").await?;
    let dealer = cards::for_tier(d("100"), discount, 2);
    assert_eq!(
        xlarge_module_sales::cost::kurus_of(before.expect("the default list"), 2)?,
        1_000
    );
    assert_eq!(xlarge_module_sales::cost::kurus_of(dealer, 2)?, 5_000);

    let list = levels::save_price_list(
        &world.owner,
        PriceListChange {
            id: None,
            version: None,
            name: "Partner gold".into(),
        },
    )
    .await?;
    let level = levels::save_partner_level(
        &world.owner,
        PartnerLevelChange {
            id: None,
            version: None,
            name: "Gold".into(),
            price_list: list.id.clone(),
            sequence: 1,
        },
    )
    .await?;
    prices::set(&world.owner, rule(&paper, 10, "7", Some(list.id))).await?;
    levels::set_customer_level(
        &world.owner,
        CustomerLevelChange {
            partner: world.partner.clone(),
            level: level.id,
            public: true,
            version: None,
        },
    )
    .await?;

    let after = prices::for_sale(
        &world.owner,
        &paper,
        Some(&world.partner),
        Decimal::ONE,
        Some(d("100")),
    )
    .await?;
    assert_eq!(
        xlarge_module_sales::cost::kurus_of(after.expect("the partner list"), 2)?,
        700
    );
    Ok(())
}
