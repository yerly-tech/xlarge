//! A line's margin is its net minus its cost, in whole kuruş (spec 178, A33).
//!
//! The cost comes through the port sales owns. No cost is unknown, never zero.
//! A quote in another currency stays unknown: pricing it would be an exchange
//! difference, which this does not add.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use rust_decimal::Decimal;
use xlarge_module_sales::actions;
use xlarge_module_sales::cost::{self, UNKNOWN, UnitCost};
use xlarge_module_sales::model::{NewLine, NewQuote, Quote};
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use super::rules::{World, ready, ready_in};

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

/// A cost that is the same for every product, or none.
struct Fixed(Option<i64>);

impl UnitCost for Fixed {
    fn unit_cost<'a>(
        &'a self,
        _handle: &'a Handle,
        _product: &'a str,
        _places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>> {
        let cost = self.0;
        Box::pin(async move { Ok(cost) })
    }
}

/// Counts how often it is asked, and answers 100 kuruş.
struct Counting(AtomicUsize);

impl UnitCost for Counting {
    fn unit_cost<'a>(
        &'a self,
        _handle: &'a Handle,
        _product: &'a str,
        _places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(Some(100)) })
    }
}

fn quote_for(partner: &str, currency: Option<&str>) -> NewQuote {
    NewQuote {
        partner: partner.into(),
        currency: currency.map(str::to_string),
        valid_until: None,
        note: None,
        prepayment_percent: None,
    }
}

fn product_line(quote: &Quote, qty: &str, price: &str) -> NewLine {
    NewLine {
        id: quote.row.id.clone(),
        version: None,
        panel: None,
        product: Some("VISIT".into()),
        variant: None,
        description: None,
        qty: d(qty),
        unit: None,
        unit_price: Some(d(price)),
        discount: None,
        vat_code: Some("KDV20".into()),
    }
}

async fn quoted(world: &World, currency: Option<&str>) -> Result<Quote> {
    let quote = actions::create(&world.ctx, quote_for(&world.customer, currency)).await?;
    let added = actions::add_line(&world.ctx, product_line(&quote, "2", "10")).await?;
    actions::get(&world.handle, &added.line.row.quote).await
}

#[tokio::test]
async fn a_line_shows_its_margin_and_an_unknown_cost_is_never_zero() -> Result<()> {
    let world = ready().await?;
    let mut quote = quoted(&world, None).await?;
    assert_eq!(quote.row.currency, "TRY");
    let line = &quote.lines[0];
    assert_eq!(line.row.product_id.as_deref(), Some("visit"));
    assert_eq!(line.net, d("20.00"));
    // Before a screen asks, the margin is the unknown word, not a nought.
    assert_eq!(line.margin, None);
    assert!(!line.margin_known);
    assert_eq!(line.margin_text, UNKNOWN);
    assert_ne!(line.margin_text, "0");

    cost::fill_from(
        &world.ctx,
        &quote.row.currency,
        &mut quote.lines,
        &Fixed(Some(250)),
    )
    .await?;
    let line = &quote.lines[0];
    // 20.00 lira is 2000 kuruş. Two units at 250 kuruş cost 500. Margin 1500.
    assert_eq!(line.margin, Some(1500));
    assert!(line.margin_known);
    assert_eq!(line.margin_text, "1500");

    cost::fill_from(
        &world.ctx,
        &quote.row.currency,
        &mut quote.lines,
        &Fixed(None),
    )
    .await?;
    let line = &quote.lines[0];
    assert_eq!(line.margin, None);
    assert!(!line.margin_known);
    assert_eq!(line.margin_text, UNKNOWN);
    assert_ne!(line.margin, Some(0));
    assert_ne!(line.margin_text, "0");

    // A known cost of nothing is the whole net, and the word for unknown is not used.
    cost::fill_from(
        &world.ctx,
        &quote.row.currency,
        &mut quote.lines,
        &Fixed(Some(0)),
    )
    .await?;
    let line = &quote.lines[0];
    assert_eq!(line.margin, Some(2000));
    assert!(line.margin_known);
    assert_eq!(line.margin_text, "2000");
    assert_ne!(line.margin_text, UNKNOWN);

    // Sold at cost: 1000 kuruş a unit, two units, net 2000 kuruş. The digit 0.
    cost::fill_from(
        &world.ctx,
        &quote.row.currency,
        &mut quote.lines,
        &Fixed(Some(1000)),
    )
    .await?;
    let line = &quote.lines[0];
    assert_eq!(line.margin, Some(0));
    assert!(line.margin_known);
    assert_eq!(line.margin_text, "0");
    Ok(())
}

#[tokio::test]
async fn a_text_line_and_another_currency_stay_unknown() -> Result<()> {
    let world = ready().await?;
    let quote = actions::create(&world.ctx, quote_for(&world.customer, None)).await?;
    let added = actions::add_line(
        &world.ctx,
        NewLine {
            product: None,
            description: Some("A note on the quote".into()),
            unit_price: Some(d("10")),
            ..product_line(&quote, "1", "10")
        },
    )
    .await?;
    let mut quote = actions::get(&world.handle, &added.line.row.quote).await?;
    cost::fill_from(
        &world.ctx,
        &quote.row.currency,
        &mut quote.lines,
        &Fixed(Some(250)),
    )
    .await?;
    assert!(quote.lines[0].row.product_id.is_none());
    assert_eq!(quote.lines[0].margin, None);
    assert_eq!(quote.lines[0].margin_text, UNKNOWN);

    let mut dollars = quoted(&world, Some("USD")).await?;
    assert_eq!(dollars.row.currency, "USD");
    cost::fill_from(
        &world.ctx,
        &dollars.row.currency,
        &mut dollars.lines,
        &Fixed(Some(250)),
    )
    .await?;
    assert_eq!(dollars.lines[0].margin, None);
    assert!(!dollars.lines[0].margin_known);
    assert_eq!(dollars.lines[0].margin_text, UNKNOWN);
    assert_ne!(dollars.lines[0].margin_text, "0");
    Ok(())
}

#[tokio::test]
async fn the_same_product_is_asked_once() -> Result<()> {
    let world = ready().await?;
    let quote = actions::create(&world.ctx, quote_for(&world.customer, None)).await?;
    let added = actions::add_line(&world.ctx, product_line(&quote, "1", "10")).await?;
    actions::add_line(&world.ctx, product_line(&quote, "1", "10")).await?;
    let mut quote = actions::get(&world.handle, &added.line.row.quote).await?;
    let asked = Counting(AtomicUsize::new(0));
    cost::fill_from(&world.ctx, &quote.row.currency, &mut quote.lines, &asked).await?;
    assert_eq!(asked.0.load(Ordering::SeqCst), 1);
    assert_eq!(quote.lines[0].margin, quote.lines[1].margin);
    Ok(())
}

/// A yen has no smaller unit and a dinar has a thousand: the net and the cost
/// meet in the whole minor units of the workspace's own currency.
#[tokio::test]
async fn a_margin_is_in_the_minor_units_of_the_workspace_s_currency() -> Result<()> {
    for (currency, price, cost, margin) in [
        // Two at 1,500 yen, each costing 1,000 yen.
        ("JPY", "1500", 1_000, 1_000),
        // Two at 1.255 dinar, each costing 1.000 dinar.
        ("KWD", "1.255", 1_000, 510),
        ("TRY", "12.55", 1_000, 510),
    ] {
        let world = ready_in(currency).await?;
        let quote = actions::create(&world.ctx, quote_for(&world.customer, None)).await?;
        let added = actions::add_line(&world.ctx, product_line(&quote, "2", price)).await?;
        let mut quote = actions::get(&world.handle, &added.line.row.quote).await?;
        assert_eq!(quote.row.currency, currency);
        cost::fill_from(
            &world.ctx,
            &quote.row.currency,
            &mut quote.lines,
            &Fixed(Some(cost)),
        )
        .await?;
        assert_eq!(quote.lines[0].margin, Some(margin), "{currency}");
        assert_eq!(quote.lines[0].margin_text, margin.to_string(), "{currency}");
    }
    Ok(())
}
