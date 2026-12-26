//! Price rules (spec 178, A27): the first match in the user's order is the price.

use rust_decimal::Decimal;
use xlarge_module_partners::model::NewPartnerTag;
use xlarge_module_sales::cost::kurus_of;
use xlarge_module_sales::model::{NewLine, NewQuote};
use xlarge_module_sales::orders::NewOrder;
use xlarge_module_sales::prices::{self, PriceRule, PriceRuleChange};
use xlarge_platform::error::Result;
use xlarge_platform::page::Page;

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn change(sequence: i64, basis: &str, amount: &str) -> PriceRuleChange {
    PriceRuleChange {
        id: None,
        version: None,
        sequence,
        product: None,
        partner: None,
        partner_tag: None,
        price_list: None,
        min_qty: None,
        valid_from: None,
        valid_to: None,
        basis: basis.into(),
        amount: d(amount),
        min_margin_kurus: None,
        archived: false,
    }
}

fn line_on(id: &str, price: Option<&str>) -> NewLine {
    NewLine {
        id: id.into(),
        version: None,
        panel: None,
        product: Some("VISIT".into()),
        variant: None,
        description: None,
        qty: Decimal::ONE,
        unit: None,
        unit_price: price.map(d),
        discount: None,
        vat_code: None,
    }
}

fn kurus(price: Decimal) -> i64 {
    kurus_of(price, 2).expect("a price in hundredths")
}

async fn save(world: &rules::World, input: PriceRuleChange) -> Result<PriceRule> {
    prices::set(&world.ctx, input).await
}

#[tokio::test]
async fn the_first_rule_prices_a_quote_an_order_and_not_a_typed_or_foreign_price() -> Result<()> {
    let world = rules::ready().await?;
    let mut half = change(10, "list", "50");
    half.product = Some("VISIT".into());
    let half = save(&world, half).await?;
    assert_eq!(half.product_sku.as_deref(), Some("VISIT"));
    let mut later = change(30, "fixed", "999");
    later.product = Some("visit".into());
    save(&world, later).await?;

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
    // What the person reads before the line is there is what is written.
    let shown =
        xlarge_module_sales::actions::line_price(&world.ctx, line_on(&quote.row.id, None)).await?;
    assert_eq!(shown.quote_label, quote.label);
    assert_eq!(shown.currency, quote.row.currency);
    let added =
        xlarge_module_sales::actions::add_line(&world.ctx, line_on(&quote.row.id, None)).await?;
    assert_eq!(added.line.row.position, 1, "asking the price added no line");
    assert_eq!(kurus(added.line.row.unit_price), 40_000);
    assert_eq!(shown.unit_price, Some(added.line.row.unit_price));

    let kept =
        xlarge_module_sales::actions::add_line(&world.ctx, line_on(&quote.row.id, Some("123")))
            .await?;
    assert_eq!(kurus(kept.line.row.unit_price), 12_300);

    let order = xlarge_module_sales::orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let ordered =
        xlarge_module_sales::orders::add_line(&world.ctx, line_on(&order.row.id, None)).await?;
    assert_eq!(kurus(ordered.line.row.unit_price), 40_000);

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
    let unpriced =
        xlarge_module_sales::actions::line_price(&world.ctx, line_on(&foreign.row.id, None))
            .await?;
    assert_eq!(unpriced.quote_label, foreign.label);
    assert_eq!(unpriced.unit_price, None);
    let typed =
        xlarge_module_sales::actions::line_price(&world.ctx, line_on(&foreign.row.id, Some("123")))
            .await?;
    assert_eq!(typed.unit_price, Some(d("123")));
    assert_eq!(typed.currency, "USD");
    let refused =
        xlarge_module_sales::actions::add_line(&world.ctx, line_on(&foreign.row.id, None)).await;
    assert_eq!(
        refused.expect_err("a foreign quote has no list").code,
        "sales.price_required"
    );

    let archived = save(
        &world,
        PriceRuleChange {
            id: Some(half.id.clone()),
            version: Some(half.version),
            archived: true,
            ..change(10, "list", "50")
        },
    )
    .await?;
    assert!(archived.archived);
    let after =
        xlarge_module_sales::actions::add_line(&world.ctx, line_on(&quote.row.id, None)).await?;
    assert_eq!(kurus(after.line.row.unit_price), 99_900);

    let tag = xlarge_module_partners::depth::add_tag(
        &world.handle,
        NewPartnerTag {
            name: "Shops".into(),
        },
    )
    .await?;
    xlarge_module_partners::depth::set_tags(
        &world.handle,
        &world.customer,
        1,
        vec![tag.id.clone()],
    )
    .await?;
    let mut grouped = change(1, "list", "25");
    grouped.partner_tag = Some(tag.id);
    save(&world, grouped).await?;
    let grouped_line =
        xlarge_module_sales::actions::add_line(&world.ctx, line_on(&quote.row.id, None)).await?;
    assert_eq!(kurus(grouped_line.line.row.unit_price), 20_000);

    let stale = prices::set(
        &world.ctx,
        PriceRuleChange {
            id: Some(half.id),
            version: Some(1),
            ..change(10, "list", "50")
        },
    )
    .await;
    assert_eq!(stale.expect_err("an old version").code, "sales.stale");
    let basis = prices::set(&world.ctx, change(1, "discount", "10")).await;
    assert_eq!(
        basis.expect_err("not a basis").code,
        "sales.price_rule_basis"
    );

    let page = prices::list(
        &world.ctx,
        Page {
            cursor: None,
            limit: None,
            query: None,
        },
    )
    .await?;
    let sequences: Vec<i64> = page.rows.iter().map(|row| row.sequence).collect();
    let mut ordered_sequences = sequences.clone();
    ordered_sequences.sort();
    assert_eq!(sequences, ordered_sequences);

    let gone = world
        .handle
        .conn()
        .query("DELETE sale_price_rule")
        .await?
        .check();
    assert!(gone.is_err(), "a price rule is archived, not deleted");
    Ok(())
}

#[tokio::test]
async fn currency_places_list_and_fixed_prices() -> Result<()> {
    for (currency, list, expected) in [
        ("TRY", "8.01", "4.01"),
        ("JPY", "801", "401"),
        ("KWD", "2.510", "1.255"),
    ] {
        let world = rules::ready_in("2026-09-30T09:00:00Z", currency).await?;
        save(&world, change(10, "list", "50")).await?;
        let found =
            prices::for_sale(&world.ctx, "visit", None, Decimal::ONE, Some(d(list))).await?;
        assert_eq!(found, Some(d(expected)), "{currency}");
        save(&world, change(1, "fixed", expected)).await?;
        let fixed = prices::for_sale(&world.ctx, "visit", None, Decimal::ONE, None).await?;
        assert_eq!(fixed, found);
    }
    Ok(())
}
