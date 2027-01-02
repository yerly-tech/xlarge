//! Every rule a quote promises (spec 013), with a test that tries to break it.

use rust_decimal::Decimal;
use xlarge_module_sales::actions;
use xlarge_module_sales::model::{
    At, LineChange, NewLine, NewQuote, PriceOf, Quote, QuoteChange, SettingPrice,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::lookup;
use xlarge_platform::page::Page;
use xlarge_platform::readings_sink::Answer;
use xlarge_platform::tenant;

/// A laboratory on 30 September 2026, with customers, a panel, a product, the
/// VAT rates and the currencies, and a manager signed in.
pub(super) struct World {
    pub(super) db: Db,
    pub(super) ctx: Ctx,
    pub(super) handle: Handle,
    pub(super) customer: String,
    supplier: String,
}

async fn ready_on(at: &str) -> Result<World> {
    ready_in(at, "TRY").await
}

pub(super) async fn ready_in(at: &str, currency: &str) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed(at).expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: Some(currency.into()),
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
    // This test quotes a test panel, which a laboratory's build brings. The
    // laboratory left the core (spec 207 step 2.5), so the test stands in for
    // it: a table of panels and the answer sales asks for by name (step 1.4).
    panels(&handle).await?;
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
    // A laboratory's quotes offer test panels: a module sales uses only where
    // the workspace has it (spec 081).
    xlarge_platform::entitlement::grant(&db, "acme", "lab_methods", None, None).await?;
    // The acceptance tests supply a payment provider through the port.
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    let grant = identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;

    let partner = |name: &str, kind: &str| {
        serde_json::from_value(serde_json::json!({ "name": name, "kind": kind }))
            .expect("a partner")
    };
    let customer =
        xlarge_module_partners::actions::create(&handle, partner("Deniz Su", "customer"))
            .await?
            .id;
    let supplier =
        xlarge_module_partners::actions::create(&handle, partner("Reagent Co", "supplier"))
            .await?
            .id;
    handle
        .conn()
        .query(
            "CREATE test_panel:water SET code = 'WATER', name = 'Drinking water panel';
             CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:test_panel_water SET panel = test_panel:water,
                 price = 1250dec, vat = 'KDV20';
             CREATE list_price:product_visit SET product = product:visit,
                 price = 800dec, vat = 'KDV20';",
        )
        .await?
        .check()?;
    Ok(World {
        db,
        ctx,
        handle,
        customer,
        supplier,
    })
}

pub(super) async fn ready() -> Result<World> {
    ready_on("2026-09-30T09:00:00Z").await
}

/// The test panels a laboratory's build brings, as this test stands in for
/// them: the table a quote's line links to, and the answer to
/// `lab_methods.panel_by_code` (a panel by its code, whatever its case).
async fn panels(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query("DEFINE TABLE OVERWRITE test_panel SCHEMALESS")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    lookup::answer("lab_methods.panel_by_code", panel_by_code);
    Ok(())
}

fn panel_by_code(handle: &Handle, question: serde_json::Value) -> Answer<'_, serde_json::Value> {
    Box::pin(async move {
        let code = lookup::field(&question, "code")?.trim().to_uppercase();
        let found: Vec<serde_json::Value> = handle
            .conn()
            .query("SELECT record::id(id) AS id, code, name FROM test_panel WHERE code = $code")
            .bind(("code", code))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(found.into_iter().next().unwrap_or_default())
    })
}

/// A line refused is the answer even when the draft order cannot be
/// cancelled: the caller gets the line's refusal and the leftover is named in
/// the log (design rule 7).
#[tokio::test]
async fn a_draft_order_with_a_refused_line_is_answered_even_when_it_cannot_be_cancelled()
-> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_order_cancel ON TABLE sales_order
             WHEN $event = 'UPDATE' AND $after.state = 'cancelled'
             THEN { THROW '{\"code\":\"test.refused\"}' };",
        )
        .await?
        .check()?;

    let refused = xlarge_module_sales::published::draft_order(
        &world.ctx,
        xlarge_module_sales::published::DraftOrder {
            partner: world.customer.clone(),
            note: None,
            lines: vec![xlarge_module_sales::published::DraftLine {
                product: Some("VISIT".into()),
                description: "A sampling visit".into(),
                qty: d("0"),
                unit_price: d("800"),
                vat_code: Some("KDV20".into()),
            }],
        },
    )
    .await
    .expect_err("a line of zero quantity");
    assert_eq!(refused.code, "sales.qty_out_of_range");

    let mut response = world
        .handle
        .conn()
        .query("SELECT count() FROM sales_order GROUP ALL")
        .await?;
    let counted: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(
        counted[0]["count"], 1,
        "the refused cancel left the draft order"
    );
    Ok(())
}

/// An order written before a loyalty amount existed stores none. The list
/// reads that as nought and still answers (spec 198).
#[tokio::test]
async fn an_order_from_before_loyalty_still_lists() -> Result<()> {
    let world = ready().await?;
    xlarge_module_sales::published::draft_order(
        &world.ctx,
        xlarge_module_sales::published::DraftOrder {
            partner: world.customer.clone(),
            note: None,
            lines: vec![xlarge_module_sales::published::DraftLine {
                product: Some("VISIT".into()),
                description: "A sampling visit".into(),
                qty: d("1"),
                unit_price: d("150"),
                vat_code: Some("KDV20".into()),
            }],
        },
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE loyalty_discount ON sales_order TYPE option<int>;
             UPDATE sales_order SET loyalty_discount = NONE, version = version + 1;",
        )
        .await?
        .check()?;
    let listed = xlarge_module_sales::orders::list(
        &world.handle,
        Page {
            limit: Some(20),
            ..Page::default()
        },
        xlarge_module_sales::model::Filter::default(),
    )
    .await?;
    assert_eq!(listed.rows.len(), 1);
    assert!(listed.rows[0].gross > Decimal::ZERO);
    Ok(())
}

/// Old major-unit discounts migrate at the document currency's places, even
/// after the document is frozen, and a second schema pass does not move them.
#[tokio::test]
async fn old_loyalty_discounts_migrate_once_on_frozen_documents() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .guarded(
            "DEFINE FIELD OVERWRITE loyalty_discount ON quote TYPE decimal DEFAULT 0dec
                 ASSERT $value >= 0dec;
             DEFINE FIELD OVERWRITE loyalty_discount ON sales_order TYPE decimal DEFAULT 0dec
                 ASSERT $value >= 0dec;
             CREATE type::record('quote', 'old-quote') SET
                 code = 'OLD-Q', partner = type::record('partner', $partner),
                 currency = 'KWD', state = 'accepted', loyalty_discount = 12.345dec,
                 created_by = type::record('app_user', $by);
             CREATE type::record('sales_order', 'old-order') SET
                 code = 'OLD-O', partner = type::record('partner', $partner),
                 currency = 'JPY', state = 'confirmed', loyalty_discount = 12dec,
                 created_by = type::record('app_user', $by);
             UPDATE _schema_version:sales SET fingerprint = NONE;",
        )
        .bind("partner", world.customer.clone())
        .bind("by", world.ctx.principal().user.clone())
        .run()
        .await
        .expect("the old loyalty fixture");
    xlarge_module_sales::migrate(&world.handle)
        .await
        .expect("the old loyalty migration");
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:sales SET fingerprint = NONE")
        .await?
        .check()?;
    xlarge_module_sales::migrate(&world.handle)
        .await
        .expect("the repeated old loyalty migration");
    xlarge_module_sales::migrate(&world.handle)
        .await
        .expect("the second old loyalty migration");

    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE loyalty_discount FROM quote
                 WHERE id = type::record('quote', 'old-quote');
             SELECT VALUE loyalty_discount FROM sales_order
                 WHERE id = type::record('sales_order', 'old-order');",
        )
        .await
        .expect("the migrated loyalty amounts")
        .check()
        .expect("the migrated loyalty readback");
    let quote: Vec<i64> = response.take(0)?;
    let order: Vec<i64> = response.take(1)?;
    assert_eq!(quote, [12_345]);
    assert_eq!(order, [12]);

    let refused = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('quote', 'old-quote')
             SET loyalty_discount = 1, version = version + 1",
        )
        .await?
        .check();
    assert!(refused.is_err(), "the migrated quote stays frozen");
    let refused = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('sales_order', 'old-order')
             SET loyalty_discount = 1, version = version + 1",
        )
        .await?
        .check();
    assert!(refused.is_err(), "the migrated order stays frozen");
    Ok(())
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn new_quote(partner: &str) -> NewQuote {
    NewQuote {
        partner: partner.into(),
        currency: None,
        valid_until: Some("2026-10-31".into()),
        note: None,
        prepayment_percent: None,
    }
}

fn line(quote: &Quote) -> NewLine {
    NewLine {
        id: quote.row.id.clone(),
        version: None,
        panel: None,
        product: None,
        variant: None,
        description: None,
        qty: Decimal::ONE,
        unit: None,
        unit_price: None,
        discount: None,
        vat_code: None,
    }
}

/// A line added, and the quote it is on as it now stands.
async fn add(world: &World, input: NewLine) -> Result<Quote> {
    let added = actions::add_line(&world.ctx, input).await?;
    actions::get(&world.handle, &added.line.row.quote).await
}

fn at(quote: &Quote) -> At {
    At {
        id: quote.row.id.clone(),
        version: quote.row.version,
    }
}

/// A quote with a panel for three samples, a visit at ten per cent off and a
/// report in English at 10 per cent VAT.
async fn a_full_quote(world: &World) -> Result<Quote> {
    let quote = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    let quote = add(
        world,
        NewLine {
            panel: Some("water".into()),
            qty: d("3"),
            ..line(&quote)
        },
    )
    .await?;
    let quote = add(
        world,
        NewLine {
            product: Some("VISIT".into()),
            discount: Some(d("10")),
            ..line(&quote)
        },
    )
    .await?;
    add(
        world,
        NewLine {
            description: Some("Report in English".into()),
            unit_price: Some(d("333.335")),
            vat_code: Some("KDV10".into()),
            ..line(&quote)
        },
    )
    .await
}

// invariant 207 208
#[tokio::test]
async fn a_quote_comes_to_the_sum_of_its_rounded_lines() -> Result<()> {
    let world = ready().await?;
    let quote = a_full_quote(&world).await?;
    assert_eq!(quote.row.currency, "TRY");
    assert_eq!(quote.lines.len(), 3);

    // The panel filled itself in: its words, list price and VAT rate.
    let panel = &quote.lines[0];
    assert_eq!(panel.row.kind, "panel");
    assert_eq!(panel.row.item.as_deref(), Some("WATER"));
    assert_eq!(panel.row.description, "WATER Drinking water panel");
    assert_eq!(
        (panel.row.unit_price, panel.row.vat_code.as_str()),
        (d("1250"), "KDV20")
    );
    assert_eq!((panel.net, panel.vat), (d("3750.00"), d("750.00")));
    // The product with its unit, ten per cent off.
    let visit = &quote.lines[1];
    assert_eq!(visit.row.unit.as_deref(), Some("PCS"));
    assert_eq!((visit.net, visit.vat), (d("720.00"), d("144.00")));
    // Words at a price typed to three places, rounded half up.
    let report = &quote.lines[2];
    assert_eq!((report.net, report.vat), (d("333.34"), d("33.33")));

    assert_eq!(quote.net, d("4803.34"));
    assert_eq!(quote.vat, d("927.33"));
    assert_eq!(quote.gross, d("5730.67"));
    let rates: Vec<(&str, Decimal, Decimal)> = quote
        .vat_by_rate
        .iter()
        .map(|share| (share.code.as_str(), share.base, share.vat))
        .collect();
    assert_eq!(
        rates,
        [
            ("KDV20", d("4470.00"), d("894.00")),
            ("KDV10", d("333.34"), d("33.33"))
        ]
    );
    Ok(())
}

#[tokio::test]
async fn quotes_are_numbered_gapless_and_a_revision_keeps_the_number() -> Result<()> {
    let world = ready().await?;
    let first = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    let refused = actions::create(&world.ctx, new_quote(&world.supplier)).await;
    assert_eq!(
        refused.expect_err("a supplier").code,
        "sales.not_a_customer"
    );
    let second = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    assert_eq!(first.label, "TKF-2026-0001");
    assert_eq!(
        second.label, "TKF-2026-0002",
        "a refused quote takes no number"
    );

    // Sent, then revised: the same number with R1, its lines copied, a draft;
    // the one it replaces can no longer be accepted.
    let quote = a_full_quote(&world).await?;
    let sent = actions::send(&world.ctx, at(&quote)).await?;
    let revised = actions::revise(&world.ctx, at(&sent)).await?;
    assert_eq!(revised.row.code, sent.row.code);
    assert_eq!(revised.label, format!("{} R1", sent.row.code));
    assert_eq!(revised.row.state, "draft");
    assert_eq!(revised.lines.len(), 3);
    assert_eq!(revised.gross, sent.gross);
    let replaced = actions::get(&world.handle, &sent.row.id).await?;
    assert_eq!(replaced.row.state, "superseded");
    let refused = actions::accept(&world.ctx, at(&replaced))
        .await
        .expect_err("superseded");
    assert_eq!(refused.code, "sales.quote_not_sent");

    // R2 from R1 once R1 is sent and rejected; an accepted one is not revised.
    let r1 = actions::send(&world.ctx, at(&revised)).await?;
    let r1 = actions::reject(&world.ctx, at(&r1)).await?;
    let r2 = actions::revise(&world.ctx, at(&r1)).await?;
    assert_eq!(r2.label, format!("{} R2", sent.row.code));
    let r2 = actions::send(&world.ctx, at(&r2)).await?;
    let r2 = actions::accept(&world.ctx, at(&r2)).await?;
    let refused = actions::revise(&world.ctx, at(&r2))
        .await
        .expect_err("accepted");
    assert_eq!(refused.code, "sales.quote_not_revisable");
    Ok(())
}

/// A revision comes to what the quote it replaces did, the loyalty discount
/// included: the code it was given for is spent and cannot be used again.
#[tokio::test]
async fn a_revision_keeps_its_loyalty_discount() -> Result<()> {
    let world = ready().await?;
    let quote = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    let quote = add(
        &world,
        NewLine {
            description: Some("Visit".into()),
            unit_price: Some(d("100")),
            vat_code: Some("KDV20".into()),
            ..line(&quote)
        },
    )
    .await?;
    let statement = xlarge_module_sales::published::loyalty_discount_statement("quote")
        .expect("a quote takes a loyalty discount");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", quote.row.id.clone()))
        .bind(("amount", 1200))
        .await?
        .check()?;
    let quote = actions::get(&world.handle, &quote.row.id).await?;
    let sent = actions::send(&world.ctx, at(&quote)).await?;
    assert_eq!(sent.gross, d("108.00"));
    let revised = actions::revise(&world.ctx, at(&sent)).await?;
    assert_eq!(revised.row.loyalty_discount, 1200);
    assert_eq!((revised.net, revised.gross), (sent.net, sent.gross));
    Ok(())
}

/// What was sent is what the customer decides on: nothing of it changes, by an
/// action or by a write straight to the database.
#[tokio::test]
async fn a_sent_quote_is_as_it_was_sent() -> Result<()> {
    let world = ready().await?;
    let quote = a_full_quote(&world).await?;
    let sent = actions::send(&world.ctx, at(&quote)).await?;
    assert_eq!(sent.row.sent_on.as_deref(), Some("2026-09-30"));

    let change = QuoteChange {
        id: sent.row.id.clone(),
        version: sent.row.version,
        partner: None,
        currency: None,
        valid_until: None,
        note: Some(Some("changed".into())),
        prepayment_percent: None,
    };
    assert_eq!(
        actions::update(&world.ctx, change)
            .await
            .expect_err("sent")
            .code,
        "sales.quote_not_draft"
    );
    assert_eq!(
        add(&world, line(&sent)).await.expect_err("sent").code,
        "sales.quote_not_draft"
    );
    let first = &sent.lines[0].row;
    let edit = LineChange {
        id: first.id.clone(),
        version: first.version,
        description: None,
        qty: Some(d("9")),
        unit: None,
        unit_price: None,
        discount: None,
        vat_code: None,
        dropship: None,
    };
    assert_eq!(
        actions::update_line(&world.handle, edit)
            .await
            .expect_err("sent")
            .code,
        "sales.quote_not_draft"
    );
    assert_eq!(
        actions::remove_line(&world.handle, &first.id)
            .await
            .expect_err("sent")
            .code,
        "sales.quote_not_draft"
    );
    for statement in [
        "UPDATE type::record('quote_line', $line) SET qty = 9dec, version = version + 1",
        "DELETE type::record('quote_line', $line)",
        "CREATE quote_line SET quote = type::record('quote', $quote), position = 9,
             description = 'Smuggled', qty = 1dec, unit_price = 1dec, vat_code = 'KDV0', vat_rate = 0dec",
        "UPDATE type::record('quote', $quote) SET note = 'changed', version = version + 1",
    ] {
        let raw = world
            .handle
            .conn()
            .query(statement)
            .bind(("line", first.id.clone()))
            .bind(("quote", sent.row.id.clone()))
            .await?
            .check();
        assert!(raw.is_err(), "the database let through: {statement}");
    }
    let after = actions::get(&world.handle, &sent.row.id).await?;
    assert_eq!(after.gross, sent.gross);
    assert_eq!(after.lines.len(), 3);
    Ok(())
}

#[tokio::test]
async fn a_draft_is_corrected_line_by_line() -> Result<()> {
    let world = ready().await?;
    let quote = a_full_quote(&world).await?;
    let visit = quote.lines[1].row.clone();
    let corrected = actions::update_line(
        &world.handle,
        LineChange {
            id: visit.id.clone(),
            version: visit.version,
            description: None,
            qty: Some(d("2")),
            unit: None,
            unit_price: None,
            discount: Some(Decimal::ZERO),
            vat_code: None,
            dropship: None,
        },
    )
    .await?;
    assert_eq!(corrected.lines[1].net, d("1600.00"));
    // A field nobody mentioned keeps what it had.
    assert_eq!(corrected.lines[1].row.unit_price, d("800"));
    let late = actions::update_line(
        &world.handle,
        LineChange {
            id: visit.id.clone(),
            version: visit.version,
            description: Some("late".into()),
            qty: None,
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
            dropship: None,
        },
    )
    .await
    .expect_err("stale");
    assert_eq!(late.code, "sales.stale");
    let fewer = actions::remove_line(&world.handle, &visit.id).await?;
    assert_eq!(fewer.lines.len(), 2);
    Ok(())
}

#[tokio::test]
async fn an_order_line_vat_refusal_marks_the_vat_code_field() -> Result<()> {
    let world = ready().await?;
    let order = xlarge_module_sales::orders::create(
        &world.ctx,
        xlarge_module_sales::orders::NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    for (vat_code, code) in [
        (None, "sales.vat_required"),
        (Some("KDV20A".to_string()), "sales.vat_not_for_sale"),
    ] {
        let err = xlarge_module_sales::orders::add_line(
            &world.ctx,
            NewLine {
                id: order.row.id.clone(),
                version: None,
                panel: None,
                product: None,
                variant: None,
                description: Some("x".into()),
                qty: Decimal::ONE,
                unit: None,
                unit_price: Some(d("1")),
                discount: None,
                vat_code,
            },
        )
        .await
        .expect_err(code);
        assert_eq!(err.code, code);
        assert_eq!(err.field.as_deref(), Some("vatCode"), "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn a_line_is_refused_what_a_quote_cannot_price() -> Result<()> {
    let world = ready().await?;
    let quote = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    for (input, code) in [
        (
            NewLine {
                panel: Some("WATER".into()),
                qty: d("1.5"),
                ..line(&quote)
            },
            "sales.panel_qty_whole",
        ),
        (
            NewLine {
                panel: Some("WATER".into()),
                product: Some("VISIT".into()),
                ..line(&quote)
            },
            "sales.line_offers_two_things",
        ),
        (
            NewLine {
                panel: Some("NOPE".into()),
                ..line(&quote)
            },
            "sales.no_such_panel",
        ),
        (
            NewLine {
                description: Some("x".into()),
                unit_price: Some(d("1")),
                vat_code: Some("KDV20A".into()),
                ..line(&quote)
            },
            "sales.vat_not_for_sale",
        ),
        (
            NewLine {
                description: Some("x".into()),
                unit_price: Some(d("1")),
                ..line(&quote)
            },
            "sales.vat_required",
        ),
        (
            NewLine {
                description: Some("x".into()),
                vat_code: Some("KDV20".into()),
                ..line(&quote)
            },
            "sales.price_required",
        ),
        (
            NewLine {
                product: Some("VISIT".into()),
                discount: Some(d("101")),
                ..line(&quote)
            },
            "sales.discount_out_of_range",
        ),
        (
            NewLine {
                product: Some("VISIT".into()),
                qty: Decimal::ZERO,
                ..line(&quote)
            },
            "sales.qty_out_of_range",
        ),
    ] {
        let err = add(&world, input).await.expect_err(code);
        assert_eq!(err.code, code);
        // The VAT box on the form is `vatCode`, so a refusal marks that one.
        if code.starts_with("sales.vat") {
            assert_eq!(err.field.as_deref(), Some("vatCode"), "{code}");
        }
    }

    // A list price is in the workspace's own currency, so a quote in euros is
    // not filled with it.
    let euros = actions::create(
        &world.ctx,
        NewQuote {
            currency: Some("eur".into()),
            ..new_quote(&world.customer)
        },
    )
    .await?;
    assert_eq!(euros.row.currency, "EUR");
    let refused = add(
        &world,
        NewLine {
            panel: Some("WATER".into()),
            ..line(&euros)
        },
    )
    .await
    .expect_err("no euro price");
    assert_eq!(refused.code, "sales.price_required");
    let priced = add(
        &world,
        NewLine {
            panel: Some("WATER".into()),
            unit_price: Some(d("30")),
            ..line(&euros)
        },
    )
    .await?;
    assert_eq!(priced.gross, d("36.00"));

    // And a currency the workspace does not offer is refused.
    let refused = actions::create(
        &world.ctx,
        NewQuote {
            currency: Some("JPY".into()),
            ..new_quote(&world.customer)
        },
    )
    .await
    .expect_err("not offered");
    assert_eq!(refused.code, "sales.currency_not_offered");
    Ok(())
}

async fn controls(ctx: &Ctx, screen: &str, id: &str, expected: &[(&str, bool)]) -> Result<()> {
    use serde_json::json;
    let source = match screen {
        "quote" => include_str!("../surfaces/quote.toml"),
        "order" => include_str!("../surfaces/order.toml"),
        _ => unreachable!(),
    };
    let surface = xlarge_catalog::SurfaceDef::parse(source).expect("screen");
    let read = actions::definitions()
        .into_iter()
        .find(|a| a.name == surface.surface)
        .expect("screen read");
    let data = json!({(screen): (read.handler)(ctx.clone(), json!({"id":id})).await?});
    for &(name, visible) in expected {
        let component = surface
            .components
            .iter()
            .find(|c| c.id == name)
            .expect("control");
        let props = json!(component.properties);
        let path = props["when"].as_str().expect("visibility");
        assert_eq!(
            data.pointer(path),
            Some(&json!(visible)),
            "{screen}.{name} at {path}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_quote_is_sent_and_accepted_only_while_it_stands() -> Result<()> {
    let world = ready().await?;
    let empty = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    controls(
        &world.ctx,
        "quote",
        &empty.row.id,
        &[("send", false), ("accept", false)],
    )
    .await?;
    let advance = actions::create(
        &world.ctx,
        NewQuote {
            prepayment_percent: Some(30),
            ..new_quote(&world.customer)
        },
    )
    .await?;
    let free = add(
        &world,
        NewLine {
            product: Some("VISIT".into()),
            unit_price: Some(Decimal::ZERO),
            ..line(&advance)
        },
    )
    .await?;
    let free = actions::send(&world.ctx, at(&free)).await?;
    controls(
        &world.ctx,
        "quote",
        &free.row.id,
        &[("accept", false), ("reject", true)],
    )
    .await?;
    assert_eq!(
        actions::send(&world.ctx, at(&empty))
            .await
            .expect_err("no lines")
            .code,
        "sales.quote_has_no_lines"
    );
    assert_eq!(
        actions::accept(&world.ctx, at(&empty))
            .await
            .expect_err("a draft")
            .code,
        "sales.quote_not_sent"
    );

    // Valid until the 30th in Istanbul: still valid at 23:30 there, which is
    // 20:30 in UTC, and not the next morning.
    let world = ready_on("2026-09-30T20:30:00Z").await?;
    let quote = actions::create(
        &world.ctx,
        NewQuote {
            valid_until: Some("2026-09-30".into()),
            ..new_quote(&world.customer)
        },
    )
    .await?;
    let quote = add(
        &world,
        NewLine {
            product: Some("VISIT".into()),
            ..line(&quote)
        },
    )
    .await?;
    controls(&world.ctx, "quote", &quote.row.id, &[("send", true)]).await?;
    let sent = actions::send(&world.ctx, at(&quote)).await?;
    controls(
        &world.ctx,
        "quote",
        &sent.row.id,
        &[("accept", true), ("send", false)],
    )
    .await?;
    let late = ready_on("2026-09-30T21:30:00Z").await?;
    let quote = actions::create(
        &late.ctx,
        NewQuote {
            valid_until: Some("2026-09-30".into()),
            ..new_quote(&late.customer)
        },
    )
    .await?;
    let quote = add(
        &late,
        NewLine {
            product: Some("VISIT".into()),
            ..line(&quote)
        },
    )
    .await?;
    let refused = actions::send(&late.ctx, at(&quote))
        .await
        .expect_err("expired");
    assert_eq!(refused.code, "sales.quote_expired");
    controls(&late.ctx, "quote", &quote.row.id, &[("send", false)]).await?;
    late.handle
        .conn()
        .query("UPDATE quote SET state = 'sent', sent_on = valid_until, version += 1")
        .await?
        .check()?;
    controls(
        &late.ctx,
        "quote",
        &quote.row.id,
        &[("accept", false), ("reject", true)],
    )
    .await?;

    // Accepted and rejected are final, whoever writes.
    let quote = a_full_quote(&world).await?;
    let sent = actions::send(&world.ctx, at(&quote)).await?;
    let rejected = actions::reject(&world.ctx, at(&sent)).await?;
    assert_eq!(
        rejected.row.decided_by.as_deref(),
        Some("manager@example.com")
    );
    let raw = world
        .handle
        .conn()
        .query("UPDATE type::record('quote', $id) SET state = 'accepted', version = version + 1")
        .bind(("id", rejected.row.id.clone()))
        .await?
        .check();
    assert!(raw.is_err(), "a rejected quote was accepted");
    Ok(())
}

/// The customer's yes is written with the event that says so, and the owner
/// and the managers are told.
#[tokio::test]
async fn accepting_a_quote_says_so_to_the_laboratory_and_the_managers() -> Result<()> {
    let world = ready().await?;
    let quote = a_full_quote(&world).await?;
    let sent = actions::send(&world.ctx, at(&quote)).await?;
    let accepted = actions::accept(&world.ctx, at(&sent)).await?;
    assert_eq!(accepted.row.state, "accepted");
    assert_eq!(accepted.row.decided_on.as_deref(), Some("2026-09-30"));

    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = $name")
        .bind(("name", actions::ACCEPTED))
        .await?;
    let said: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(said.len(), 1);
    assert_eq!(said[0]["quote"], accepted.row.id);
    assert_eq!(said[0]["code"], accepted.label);
    assert_eq!(said[0]["partner"], world.customer);
    assert_eq!(said[0]["samples"].as_str().map(d), Some(d("3")));

    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE role FROM notification WHERE code = 'sales.told.quote_accepted'")
        .await?;
    let told: Vec<Option<String>> = response.take(0)?;
    assert_eq!(told.len(), 2, "the owner and the managers");

    // A stale second press moves nothing and says nothing twice.
    let again = actions::accept(&world.ctx, at(&sent))
        .await
        .expect_err("stale");
    assert_eq!(again.code, "sales.quote_not_sent");
    Ok(())
}

#[tokio::test]
async fn a_product_s_list_price_and_vat_are_set_where_it_is_read() -> Result<()> {
    let world = ready().await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM product WHERE sku = 'VISIT'")
        .await?;
    let product: Option<String> = response.take(0)?;
    let product = product.expect("the visit");
    let price = actions::price_of(
        &world.ctx,
        PriceOf {
            product: Some(product.clone()),
            panel: None,
        },
    )
    .await?;
    assert_eq!(
        (price.price, price.vat.as_deref()),
        (Some(d("800")), Some("KDV20"))
    );
    assert_eq!(price.currency, "TRY");

    let set = actions::set_price(
        &world.ctx,
        SettingPrice {
            id: price.id.clone(),
            version: None,
            price: Some(Some(d("900"))),
            vat: Some(Some("KDV10".into())),
        },
    )
    .await?;
    assert_eq!(
        (set.price, set.vat.as_deref()),
        (Some(d("900")), Some("KDV10"))
    );
    let refused = actions::set_price(
        &world.ctx,
        SettingPrice {
            id: price.id,
            version: None,
            price: None,
            vat: Some(Some("KDV10A".into())),
        },
    )
    .await
    .expect_err("a purchase rate");
    assert_eq!(refused.code, "sales.vat_not_for_sale");
    Ok(())
}

/// The year a row made now is counted in: the database stamps it by its own
/// clock, and the figures are asked for as Istanbul counts days.
fn this_year() -> i32 {
    xlarge_platform::clock::LocalDay::of(chrono::Utc::now(), "Europe/Istanbul").year()
}

/// A year's quotes in figures, worked out from the quotes themselves: the win
/// rate is none, not nought, before anything is decided, and what was won is
/// kept apart per currency. Another workspace's figures are its own.
// invariant 344 345 360
#[tokio::test]
async fn a_year_s_quotes_in_figures() -> Result<()> {
    let world = ready().await?;
    let none = actions::figures(&world.handle, this_year(), "Europe/Istanbul").await?;
    assert_eq!((none.total, none.win_rate), (0, None));

    let won = a_full_quote(&world).await?;
    let won = actions::send(&world.ctx, at(&won)).await?;
    actions::accept(&world.ctx, at(&won)).await?;
    let lost = a_full_quote(&world).await?;
    let lost = actions::send(&world.ctx, at(&lost)).await?;
    actions::reject(&world.ctx, at(&lost)).await?;
    let waiting = a_full_quote(&world).await?;
    actions::send(&world.ctx, at(&waiting)).await?;
    a_full_quote(&world).await?;
    let euros = actions::create(
        &world.ctx,
        NewQuote {
            currency: Some("EUR".into()),
            ..new_quote(&world.customer)
        },
    )
    .await?;
    let euros = add(
        &world,
        NewLine {
            description: Some("Report".into()),
            unit_price: Some(d("30")),
            vat_code: Some("KDV20".into()),
            ..line(&euros)
        },
    )
    .await?;
    let euros = actions::send(&world.ctx, at(&euros)).await?;
    actions::accept(&world.ctx, at(&euros)).await?;

    let figures = actions::figures(&world.handle, this_year(), "Europe/Istanbul").await?;
    assert_eq!(
        (
            figures.total,
            figures.draft,
            figures.sent,
            figures.accepted,
            figures.rejected
        ),
        (5, 1, 1, 2, 1)
    );
    assert_eq!(figures.win_rate, Some(d("66.7")));
    let value: Vec<(&str, Decimal)> = figures
        .accepted_value
        .iter()
        .map(|amount| (amount.currency.as_str(), amount.amount))
        .collect();
    assert_eq!(value, [("EUR", d("30.00")), ("TRY", d("4803.34"))]);
    assert_eq!(figures.accepted_value_text, "30.00 EUR · 4803.34 TRY");
    assert_eq!(
        actions::figures(&world.handle, 2025, "Europe/Istanbul")
            .await?
            .total,
        0
    );

    let globex = world.db.tenant(&TenantId::parse("globex")?).await?;
    xlarge_module_sales::migrate(&globex).await?;
    assert_eq!(
        actions::figures(&globex, this_year(), "Europe/Istanbul")
            .await?
            .total,
        0
    );
    Ok(())
}

/// A loyalty amount taken off a won quote is part of the year's won value.
/// The quote screen already takes it off. The year's figure used to add the
/// lines alone, so a 120.00 quote with 12.00 off was won at 100.00 net.
#[tokio::test]
async fn a_years_won_value_takes_off_the_loyalty_discount() -> Result<()> {
    let world = ready().await?;
    let quote = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    let quote = add(
        &world,
        NewLine {
            description: Some("Visit".into()),
            unit_price: Some(d("100")),
            vat_code: Some("KDV20".into()),
            ..line(&quote)
        },
    )
    .await?;
    assert_eq!(quote.gross, d("120.00"));
    let statement = xlarge_module_sales::published::loyalty_discount_statement("quote")
        .expect("a quote takes a loyalty discount");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", quote.row.id.clone()))
        .bind(("amount", 1200))
        .await?
        .check()?;
    let quote = actions::get(&world.handle, &quote.row.id).await?;
    assert_eq!(quote.row.loyalty_discount, 1200);
    assert_eq!((quote.net, quote.gross), (d("90.00"), d("108.00")));
    let quote = actions::send(&world.ctx, at(&quote)).await?;
    actions::accept(&world.ctx, at(&quote)).await?;

    let figures = actions::figures(&world.handle, this_year(), "Europe/Istanbul").await?;
    assert_eq!(figures.accepted, 1);
    let value: Vec<(&str, Decimal)> = figures
        .accepted_value
        .iter()
        .map(|amount| (amount.currency.as_str(), amount.amount))
        .collect();
    assert_eq!(value, [("TRY", d("90.00"))]);
    assert_eq!(figures.accepted_value_text, "90.00 TRY");
    Ok(())
}

/// A quote printed in a language the workspace wrote its own words for
/// carries them above its heading and under its totals; one printed in
/// another prints as before (spec 133).
#[tokio::test]
async fn a_quote_prints_the_workspace_s_own_closing_words_in_their_language() -> Result<()> {
    let world = ready().await?;
    let quote = a_full_quote(&world).await?;
    xlarge_platform::document_words::write(
        &world.ctx,
        xlarge_platform::document_words::Writing {
            id: None,
            kind: Some("quote".into()),
            language: Some("tr".into()),
            opening: None,
            closing: Some("Prices hold for thirty days.".into()),
            version: Some(0),
        },
    )
    .await?;
    let in_turkish = actions::sheet(&world.ctx, &quote.row.id, Some("tr")).await?;
    let kinds: Vec<&str> = in_turkish["printed"]["blocks"]
        .as_array()
        .expect("the page's parts")
        .iter()
        .map(|part| part["kind"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(kinds, ["lines", "table", "totals", "text"], "{in_turkish}");
    assert_eq!(
        in_turkish["printed"]["blocks"][3]["text"],
        "Prices hold for thirty days."
    );
    let in_english = actions::sheet(&world.ctx, &quote.row.id, Some("en")).await?;
    assert!(in_english["printed"]["blocks"].is_null(), "{in_english}");
    Ok(())
}

/// The printed quote carries its number, customer and totals with its lines,
/// the totals at the currency's places.
#[tokio::test]
async fn a_quote_prints_with_its_heading_and_totals() -> Result<()> {
    let world = ready().await?;
    let quote = a_full_quote(&world).await?;
    let sheet = actions::sheet(&world.ctx, &quote.row.id, None).await?;
    assert_eq!(sheet["rows"].as_array().map(Vec::len), Some(3));
    let said = |part: &str| -> Vec<(String, String)> {
        sheet["printed"][part]
            .as_array()
            .expect("lines")
            .iter()
            .map(|line| {
                (
                    line["label"].as_str().unwrap_or("").to_string(),
                    line["value"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    };
    let heading = said("heading");
    assert!(heading.contains(&("sales.field.code".into(), quote.label.clone())));
    assert!(heading.contains(&("sales.field.partner".into(), "Deniz Su".into())));
    assert!(heading.contains(&("sales.field.valid_until".into(), "2026-10-31".into())));
    let closing = said("closing");
    assert_eq!(
        closing.first().map(|line| line.1.as_str()),
        Some("4803.34 TRY")
    );
    assert!(closing.contains(&("sales.field.vat_amount".into(), "KDV20 · 894.00 TRY".into())));
    assert_eq!(
        closing.last().map(|line| line.1.as_str()),
        Some("5730.67 TRY")
    );
    Ok(())
}

fn order_at(order: &xlarge_module_sales::orders::Order) -> At {
    At {
        id: order.row.id.clone(),
        version: order.row.version,
    }
}

// spec 015
#[tokio::test]
async fn an_order_is_numbered_corrected_while_a_draft_and_then_as_confirmed() -> Result<()> {
    use xlarge_module_sales::orders::{self, NewOrder};
    let world = ready().await?;
    let new = || NewOrder {
        partner: world.customer.clone(),
        currency: None,
        note: None,
    };
    let order = orders::create(&world.ctx, new()).await?;
    assert_eq!(order.row.code, "SIP-2026-0001");
    assert_eq!(
        orders::create(&world.ctx, new()).await?.row.code,
        "SIP-2026-0002"
    );
    assert!(order.draft);

    // A supplier is not sold to.
    let err = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.supplier.clone(),
            ..new()
        },
    )
    .await
    .expect_err("a supplier");
    assert_eq!(err.code, "sales.not_a_customer");

    // Nothing to confirm without a line.
    controls(
        &world.ctx,
        "order",
        &order.row.id,
        &[("confirm", false), ("add_product", true)],
    )
    .await?;
    let err = orders::confirm(&world.ctx, order_at(&order))
        .await
        .expect_err("no lines");
    assert_eq!(err.code, "sales.order_has_no_lines");

    let blank = NewLine {
        id: order.row.id.clone(),
        version: None,
        panel: None,
        product: None,
        variant: None,
        description: None,
        qty: d("2"),
        unit: None,
        unit_price: None,
        discount: None,
        vat_code: None,
    };
    let added = orders::add_line(
        &world.ctx,
        NewLine {
            product: Some("VISIT".into()),
            ..blank.clone()
        },
    )
    .await?;
    assert_eq!(added.order_code, "SIP-2026-0001");
    let order = orders::get(&world.ctx, &order.row.id).await?;
    // Two visits at 800 and 20 per cent VAT.
    controls(&world.ctx, "order", &order.row.id, &[("confirm", true)]).await?;
    assert_eq!(order.gross, d("1920.00"));

    let order = orders::confirm(&world.ctx, order_at(&order)).await?;
    assert!(order.confirmed);
    assert_eq!(order.row.confirmed_on.as_deref(), Some("2026-09-30"));

    // spec 178 A40: a confirmed order takes a new line, and that line's VAT
    // can change. Quantity, price and the rest stay as confirmed.
    // The screen offers no new line: what adds one here is a re-invoiced
    // expense, through the action.
    let shut = [
        ("add_panel", false),
        ("add_product", false),
        ("add_matrix", false),
        ("add_text", false),
        ("confirm", false),
    ];
    controls(&world.ctx, "order", &order.row.id, &shut).await?;
    let added = orders::add_line(
        &world.ctx,
        NewLine {
            product: Some("VISIT".into()),
            ..blank.clone()
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(order.lines.len(), 2);
    let err = orders::update_line(
        &world.ctx,
        xlarge_module_sales::model::LineChange {
            id: added.line.row.id.clone(),
            version: added.line.row.version,
            description: None,
            qty: Some(d("9")),
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
            dropship: None,
        },
    )
    .await
    .expect_err("quantity stays");
    assert_eq!(err.code, "sales.order_not_draft");
    let changed = orders::update_line(
        &world.ctx,
        xlarge_module_sales::model::LineChange {
            id: added.line.row.id.clone(),
            version: added.line.row.version,
            description: None,
            qty: None,
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: Some("KDV10".into()),
            dropship: None,
        },
    )
    .await?;
    let line = changed
        .lines
        .iter()
        .find(|line| line.row.id == added.line.row.id)
        .expect("the new line");
    assert_eq!(line.row.vat_code, "KDV10");
    let err = world
        .handle
        .conn()
        .query("UPDATE sales_order_line SET qty = 5dec, version = version + 1")
        .await?
        .check()
        .expect_err("the database refuses a new quantity too");
    assert!(err.to_string().contains("sales.order_not_draft"), "{err}");

    // Cancelled, and then nothing more.
    let order = orders::cancel(&world.ctx, order_at(&order)).await?;
    controls(&world.ctx, "order", &order.row.id, &shut).await?;
    assert_eq!(order.row.state, "cancelled");
    let err = orders::cancel(&world.ctx, order_at(&order))
        .await
        .expect_err("already");
    assert_eq!(err.code, "sales.order_cannot_move");
    let err = orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            product: Some("VISIT".into()),
            ..blank
        },
    )
    .await
    .expect_err("cancelled");
    assert_eq!(err.code, "sales.order_not_draft");
    Ok(())
}

/// The salesperson is part of what was confirmed. The door already refuses
/// the screen. A direct write that only bumps the version meets the same
/// wall. A draft still takes the change.
#[tokio::test]
async fn a_confirmed_order_keeps_its_salesperson() -> Result<()> {
    use xlarge_module_sales::orders::{self, NewOrder};
    let world = ready().await?;
    let seller = identity::create_user(
        &world.handle,
        NewUser {
            email: "seller@example.com".into(),
            name: "Seller".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        order.row.salesperson.as_deref(),
        Some("manager@example.com")
    );
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
        },
    )
    .await?;
    // A draft still takes another salesperson, written past the door.
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('sales_order', $id) SET
                 salesperson = type::record('app_user', $who),
                 version = version + 1",
        )
        .bind(("id", order.row.id.clone()))
        .bind(("who", seller.id.clone()))
        .await?
        .check()?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(order.row.salesperson.as_deref(), Some("seller@example.com"));
    let order = orders::confirm(&world.ctx, order_at(&order)).await?;
    let err = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('sales_order', $id) SET
                 salesperson = type::record('app_user', $who),
                 version = version + 1",
        )
        .bind(("id", order.row.id.clone()))
        .bind(("who", world.ctx.principal().user.clone()))
        .await?
        .check()
        .expect_err("a confirmed order keeps its salesperson");
    assert!(err.to_string().contains("sales.order_not_draft"), "{err}");
    let after = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(after.row.salesperson.as_deref(), Some("seller@example.com"));
    Ok(())
}

// spec 015
#[tokio::test]
async fn an_accepted_quote_becomes_one_order_with_its_lines() -> Result<()> {
    use xlarge_module_sales::model::ById;
    use xlarge_module_sales::orders;
    let world = ready().await?;
    let quote = a_full_quote(&world).await?;

    // Not before it is accepted.
    let err = orders::from_quote(
        &world.ctx,
        ById {
            id: quote.row.id.clone(),
        },
    )
    .await
    .expect_err("a draft quote");
    assert_eq!(err.code, "sales.quote_not_accepted");

    let quote = actions::send(&world.ctx, at(&quote)).await?;
    let quote = actions::accept(&world.ctx, at(&quote)).await?;
    assert!(quote.orderable);
    xlarge_platform::utm::remember(
        &world.handle,
        "quote",
        &quote.row.id,
        xlarge_platform::utm::Capture {
            source: Some("newsletter".into()),
            medium: Some("email".into()),
            campaign: Some("spring".into()),
        },
    )
    .await?;

    let order = orders::from_quote(
        &world.ctx,
        ById {
            id: quote.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(order.row.partner, world.customer);
    assert_eq!(order.lines.len(), quote.lines.len());
    assert_eq!(order.gross, quote.gross);
    assert_eq!(order.from_quote.len(), 1);
    assert_eq!(order.from_quote[0].label, quote.row.code);
    let kept = xlarge_platform::utm::of(&world.handle, "order", &order.row.id)
        .await?
        .expect("the campaign followed the quote");
    assert_eq!(kept.campaign.as_deref(), Some("spring"));

    // Once: the quote now shows its order and offers no second.
    let quote = actions::get(&world.handle, &quote.row.id).await?;
    assert!(!quote.orderable);
    assert_eq!(quote.orders.len(), 1);
    let err = orders::from_quote(
        &world.ctx,
        ById {
            id: quote.row.id.clone(),
        },
    )
    .await
    .expect_err("a second order");
    assert_eq!(err.code, "sales.quote_has_an_order");
    Ok(())
}

/// What a customer is shown of their quotes (spec 018): every one that left
/// draft, and no draft; another customer's quote is not theirs to find.
// invariant 858
#[tokio::test]
async fn a_customer_is_shown_no_draft_and_no_one_else_s_quote() -> Result<()> {
    let world = ready().await?;
    let draft = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    let sent = a_full_quote(&world).await?;
    let sent = actions::send(&world.ctx, at(&sent)).await?;
    let shown = xlarge_module_sales::published::quotes_for_customer(
        &world.handle,
        &world.customer,
        "2026-09-30",
    )
    .await?;
    let ids: Vec<&str> = shown.iter().map(|quote| quote.id.as_str()).collect();
    assert_eq!(ids, vec![sent.row.id.as_str()]);
    assert!(shown[0].open);
    for (partner, quote) in [
        (&world.customer, &draft.row.id),
        (&world.supplier, &sent.row.id),
    ] {
        let refused = xlarge_module_sales::published::quote_for_customer(
            &world.handle,
            partner,
            quote,
            "2026-09-30",
        )
        .await
        .expect_err("a draft, or another partner's quote, was found");
        assert_eq!(refused.code, "sales.no_such_quote");
    }
    Ok(())
}

#[test]
fn partner_choices_match_the_form() {
    for source in [
        include_str!("../surfaces/order.toml"),
        include_str!("../surfaces/order_form.toml"),
        include_str!("../surfaces/price_rules.toml"),
        include_str!("../surfaces/quote.toml"),
        include_str!("../surfaces/quote_form.toml"),
        include_str!("../surfaces/subscriptions.toml"),
    ] {
        let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
        let pickers = screen.pickers();
        let picker = pickers
            .iter()
            .find(|p| p.from == "partners.list")
            .expect("filtered partners");
        let read = screen
            .reads
            .iter()
            .find(|r| r.key() == picker.key)
            .expect("picker read");
        assert_eq!(read.action, picker.from);
        let args = read.with.as_ref().expect("picker filters");
        assert_eq!(args["kind"].as_str(), Some("customer"));
    }
}

/// An order made from an accepted quote comes to what the customer accepted,
/// the loyalty discount included.
#[tokio::test]
async fn an_order_from_a_quote_keeps_its_loyalty_discount() -> Result<()> {
    let world = ready().await?;
    let quote = actions::create(&world.ctx, new_quote(&world.customer)).await?;
    let quote = add(
        &world,
        NewLine {
            description: Some("Visit".into()),
            unit_price: Some(d("100")),
            vat_code: Some("KDV20".into()),
            ..line(&quote)
        },
    )
    .await?;
    let statement = xlarge_module_sales::published::loyalty_discount_statement("quote")
        .expect("a quote takes a loyalty discount");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", quote.row.id.clone()))
        .bind(("amount", 1200))
        .await?
        .check()?;
    let quote = actions::get(&world.handle, &quote.row.id).await?;
    let sent = actions::send(&world.ctx, at(&quote)).await?;
    let accepted = actions::accept(&world.ctx, at(&sent)).await?;
    assert_eq!(accepted.gross, d("108.00"));
    let order = xlarge_module_sales::orders::from_quote(
        &world.ctx,
        serde_json::from_value(serde_json::json!({ "id": accepted.row.id })).expect("an id"),
    )
    .await?;
    assert_eq!(order.row.loyalty_discount, 1200);
    assert_eq!((order.net, order.gross), (accepted.net, accepted.gross));
    Ok(())
}
