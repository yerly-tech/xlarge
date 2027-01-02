//! A draft becomes a supplier invoice only when a person confirms it onto an
//! order (spec 184). With no order, `purchase_invoice` stays empty.

use rust_decimal::Decimal;
use xlarge_module_edocument::actions;
use xlarge_module_purchase::model::{At, NewLine, NewOrder, Order, Receiving};
use xlarge_module_purchase::orders;
use xlarge_platform::approval::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    buyer: Ctx,
    manager: Ctx,
    supplier: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn file(number: &str, uuid: &str, day: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoice xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
<cbc:CustomizationID>TR1.2</cbc:CustomizationID>
<cbc:ProfileID>TEMELFATURA</cbc:ProfileID>
<cbc:ID>{number}</cbc:ID>
<cbc:UUID>{uuid}</cbc:UUID>
<cbc:IssueDate>{day}</cbc:IssueDate>
<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode>
<cac:AccountingSupplierParty><cac:Party>
<cac:PartyName><cbc:Name>Reagent Co</cbc:Name></cac:PartyName>
</cac:Party></cac:AccountingSupplierParty>
<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">200.00</cbc:TaxAmount></cac:TaxTotal>
<cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID="TRY">1000.00</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal>
<cac:InvoiceLine>
<cbc:ID>1</cbc:ID>
<cbc:InvoicedQuantity unitCode="KGM">10</cbc:InvoicedQuantity>
<cbc:LineExtensionAmount currencyID="TRY">1000.00</cbc:LineExtensionAmount>
<cac:Item><cbc:Name>Sulphuric acid</cbc:Name></cac:Item>
</cac:InvoiceLine>
</Invoice>"#
    )
}

async fn ready() -> Result<World> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<World> {
    let db = Db::in_memory().await?;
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
    for module in ["stock", "purchase"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed_locations(&handle).await?;
    xlarge_module_purchase::migrate(&handle).await?;
    xlarge_module_purchase::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_edocument::migrate(&handle).await?;
    for (email, role) in [
        ("buyer@example.com", Role::Operator),
        ("manager@example.com", Role::Manager),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    let supplier = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Reagent Co", "kind": "supplier" }))
            .expect("a supplier"),
    )
    .await?
    .id;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let buyer = acting_as(&db, &handle, "buyer@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    Ok(World {
        db,
        handle,
        buyer,
        manager,
        supplier,
    })
}

async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn step_of(handle: &Handle, order: &str) -> Result<String> {
    let steps: Vec<String> = handle
        .conn()
        .query(
            "LET $request = (SELECT VALUE request FROM type::record('purchase_order', $id))[0];
             SELECT VALUE record::id(id) FROM approval_step
                 WHERE request = type::record('approval_request', $request) AND decision = NONE
                 ORDER BY position LIMIT 1;",
        )
        .bind(("id", order.to_string()))
        .await
        .map_err(AppError::from)?
        .take(1)
        .map_err(AppError::from)?;
    steps
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("no step waiting"))
}

async fn decide(world: &World, order: &str) -> Result<Outcome> {
    let step = step_of(&world.handle, order).await?;
    approval::decide(
        &world.manager,
        &xlarge_module_purchase::approvals::definitions(),
        &step,
        "approved",
    )
    .await
}

async fn an_order(world: &World) -> Result<Order> {
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("10"),
            unit: Some("KG".into()),
            unit_price: d("100"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::submit(
        &world.buyer,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    decide(world, &order.row.id).await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("10"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    orders::get(&world.handle, &order.row.id).await
}

async fn invoices(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_invoice")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[tokio::test]
async fn a_draft_is_not_a_supplier_invoice_until_an_order_is_named() -> Result<()> {
    let world = ready().await?;
    let day = world.buyer.today().to_string();
    let draft = actions::receive(
        &world.handle,
        &file("EDO2026000000001", "uuid-order", &day),
        world.buyer.today().date,
    )
    .await?;
    assert_eq!((draft.net_kurus, draft.vat_kurus), (100_000, 20_000));

    let err = actions::confirm(&world.buyer, &draft.id, draft.version, None)
        .await
        .expect_err("no order");
    assert_eq!(err.code, "edocument.name_the_order");
    assert!(
        invoices(&world.handle).await?.is_empty(),
        "naming no order inserts no supplier invoice"
    );
    let still = actions::get(&world.handle, &draft.id).await?;
    assert!(!still.confirmed);

    let order = an_order(&world).await?;
    let confirmed =
        actions::confirm(&world.buyer, &draft.id, still.version, Some(&order.row.id)).await?;
    assert!(confirmed.confirmed);
    assert!(confirmed.purchase_invoice.is_some());
    assert_eq!(confirmed.order_id.as_deref(), Some(order.row.id.as_str()));
    assert_eq!(invoices(&world.handle).await?.len(), 1);

    let err = actions::confirm(
        &world.buyer,
        &draft.id,
        confirmed.version,
        Some(&order.row.id),
    )
    .await
    .expect_err("twice");
    assert_eq!(err.code, "edocument.already_confirmed");
    assert_eq!(invoices(&world.handle).await?.len(), 1);
    Ok(())
}

/// The supplier invoice can commit and the draft update can miss its version.
/// The invoice is then already entered, and a retry must still record it on
/// the draft. A second invoice is not created.
#[tokio::test]
async fn a_lost_draft_update_still_records_the_supplier_invoice() -> Result<()> {
    let world = ready().await?;
    let day = world.buyer.today().to_string();
    let draft = actions::receive(
        &world.handle,
        &file("EDO2026000000002", "uuid-retry", &day),
        world.buyer.today().date,
    )
    .await?;
    let order = an_order(&world).await?;
    let confirmed =
        actions::confirm(&world.buyer, &draft.id, draft.version, Some(&order.row.id)).await?;
    let invoice = confirmed.purchase_invoice.clone().expect("the invoice");
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('edocument_draft', $id) SET
                 confirmed = false, purchase_invoice = NONE, version = version + 1",
        )
        .bind(("id", draft.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let open = actions::get(&world.handle, &draft.id).await?;
    assert!(!open.confirmed);
    let again =
        actions::confirm(&world.buyer, &draft.id, open.version, Some(&order.row.id)).await?;
    assert!(again.confirmed);
    assert_eq!(again.purchase_invoice.as_deref(), Some(invoice.as_str()));
    assert_eq!(invoices(&world.handle).await?.len(), 1);
    Ok(())
}

/// Two companies read one file. The copy of the second is not confirmed onto the
/// first one's order: that company has its own, and no supplier invoice is
/// entered before that is said.
#[tokio::test]
async fn a_copy_is_not_confirmed_where_the_file_already_has_a_draft() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    let day = world.buyer.today();
    let read = || file("EDO2026000000004", "uuid-copy", &day.to_string());
    let copy = actions::receive(&world.handle, &read(), day.date).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE company:south SET name = 'South';
             UPDATE edocument_draft SET company = company:south, version = version + 1;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let own = actions::receive(&world.handle, &read(), day.date).await?;
    assert_ne!(own.id, copy.id);
    let server = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let refused = actions::confirm(&server, &copy.id, copy.version + 1, Some(&order.row.id))
        .await
        .expect_err("the order's company has a draft of this file");
    assert_eq!(refused.code, "edocument.already_there");
    assert_eq!(refused.field.as_deref(), Some("orderId"));
    assert!(invoices(&world.handle).await?.is_empty());
    let confirmed =
        actions::confirm(&world.buyer, &own.id, own.version, Some(&order.row.id)).await?;
    assert!(confirmed.confirmed);
    // The other copy is entered nowhere from now on.
    let again = actions::confirm(&server, &copy.id, copy.version + 1, Some("another"))
        .await
        .expect_err("the invoice of this file is entered");
    assert_eq!(again.code, "edocument.entered_once");
    assert_eq!(invoices(&world.handle).await?.len(), 1);
    Ok(())
}

/// A file that says no company is read in the one its reader works in. Once it
/// is confirmed onto another company's order it is that company's, and so is
/// the Peppol document it came in.
#[tokio::test]
async fn a_confirmed_draft_goes_where_its_supplier_invoice_is() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    let day = world.buyer.today();
    let draft = actions::receive(
        &world.handle,
        &file("EDO2026000000003", "uuid-moves", &day.to_string()),
        day.date,
    )
    .await?;
    let run = async |sql: &str| -> Result<Vec<String>> {
        let mut response = world
            .handle
            .conn()
            .query(sql.to_string())
            .bind(("draft", draft.id.clone()))
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    };
    run("CREATE company:south SET name = 'South' RETURN VALUE name").await?;
    run("UPDATE type::record('edocument_draft', $draft) SET
             company = company:south, version = version + 1 RETURN VALUE number")
    .await?;
    run(
        "CREATE account_peppol SET company = company:south, draft = $draft,
             direction = 'received', document_id = 'R-MOVES',
             sender_scheme = '0088', sender_id = '1', receiver_scheme = '0088',
             receiver_id = '2', document_type = 'invoice', state = 'received'
         RETURN VALUE document_id",
    )
    .await?;
    let user = identity::get_user(&world.handle, "buyer@example.com").await?;
    for company in ["the", "south"] {
        identity::add_company_member(&world.handle, company, &user.id).await?;
    }
    let both = acting_as(&world.db, &world.handle, "buyer@example.com").await?;
    actions::confirm(&both, &draft.id, 2, Some(&order.row.id)).await?;
    for table in ["edocument_draft", "account_peppol"] {
        let company = run(&format!("SELECT VALUE record::id(company) FROM {table}")).await?;
        assert_eq!(company, ["the"], "{table}");
    }
    Ok(())
}

#[tokio::test]
async fn incoming_amounts_keep_the_file_currency_through_confirmation() -> Result<()> {
    for (currency, net, vat, net_minor, vat_minor) in [
        ("TRY", "1000.01", "200.02", 100001, 20002),
        ("JPY", "1001", "201", 1001, 201),
        ("KWD", "1000.001", "200.002", 1000001, 200002),
    ] {
        let world = ready_in(currency).await?;
        let order = an_order(&world).await?;
        let day = world.buyer.today();
        let xml = file("EDO2026000000001", "uuid-money", &day.to_string())
            .replace("TRY", currency)
            .replace("1000.00", net)
            .replace("200.00", vat)
            .replace("<cac:Item>", &format!(r#"<cac:TaxTotal><cbc:TaxAmount currencyID="{currency}">{vat}</cbc:TaxAmount></cac:TaxTotal><cac:Item>"#));
        let draft = actions::receive(&world.handle, &xml, day.date).await?;
        assert_eq!(
            (draft.net_kurus, draft.vat_kurus),
            (net_minor, vat_minor),
            "{currency}"
        );
        let lines = actions::lines(&world.handle, &draft.id).await?;
        assert_eq!(lines[0].qty, d("10"));
        assert_eq!(lines[0].net_kurus, net_minor);
        assert_eq!(lines[0].vat_kurus, vat_minor);
        actions::confirm(&world.buyer, &draft.id, draft.version, Some(&order.row.id)).await?;
        let mut result = world
            .handle
            .conn()
            .query("SELECT VALUE [net, vat, net_base + vat_base] FROM purchase_invoice")
            .await
            .map_err(AppError::from)?;
        let amounts: Vec<Vec<Decimal>> = result.take(0).map_err(AppError::from)?;
        assert_eq!(
            amounts,
            vec![vec![d(net), d(vat), d(net) + d(vat)]],
            "{currency}"
        );
    }
    Ok(())
}

/// The one supplier's bill of this workspace: its net, its VAT, its currency.
async fn the_bill(world: &World) -> Result<(Decimal, Decimal, String)> {
    let bills: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query("SELECT <string> net AS net, <string> vat AS vat, currency FROM purchase_invoice")
        .await?
        .take(0)?;
    assert_eq!(bills.len(), 1);
    let said = |field: &str| bills[0][field].as_str().expect("said").replace("dec", "");
    Ok((d(&said("net")), d(&said("vat")), said("currency")))
}

/// A line with a discount, in our own file, in one whose sender says only what
/// was taken off and not the rate, and in one that says neither but the line's
/// amount: the supplier's bill is what is left, and the VAT on that.
#[tokio::test]
async fn a_bill_from_a_file_with_a_discount_is_what_is_left() -> Result<()> {
    let (invoice, seller) = super::incoming::discounted();
    let own = xlarge_module_invoice::ubl::document(&invoice, &seller);
    let rate = "<cbc:MultiplierFactorNumeric>0.2</cbc:MultiplierFactorNumeric>";
    let base = r#"<cbc:BaseAmount currencyID="TRY">1250.00</cbc:BaseAmount>"#;
    assert!(own.contains(rate) && own.contains(base), "{own}");
    for xml in [
        own.clone(),
        own.replace(rate, ""),
        own.replace(rate, "").replace(base, ""),
    ] {
        let world = ready().await?;
        let order = an_order(&world).await?;
        let day = world.buyer.today();
        let xml = xml.replace("2026-01-15", &day.to_string());
        let draft = actions::receive(&world.handle, &xml, day.date).await?;
        let lines = actions::lines(&world.handle, &draft.id).await?;
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].name, "Paper");
        assert_eq!((lines[0].net_kurus, lines[0].vat_kurus), (100_000, 20_000));
        actions::confirm(&world.buyer, &draft.id, draft.version, Some(&order.row.id)).await?;
        assert_eq!(the_bill(&world).await?, (d("1000"), d("200"), "TRY".into()));
    }
    Ok(())
}

/// The same invoice as it comes over Peppol, its discount in the price, and as
/// another sender writes it, with the amount taken off said on the line.
#[tokio::test]
async fn a_bill_over_peppol_with_a_discount_is_what_is_left() -> Result<()> {
    super::peppol::wired();
    for sent in [super::peppol::IN_THE_PRICE, super::peppol::ON_THE_LINE] {
        let world = ready().await?;
        let order = an_order(&world).await?;
        let receiver = xlarge_module_edocument::peppol::Participant {
            scheme: "0088".into(),
            id: sent.into(),
        };
        let rows = xlarge_module_edocument::network::receive_from(&world.handle, &receiver).await?;
        let draft = rows[0].draft.as_deref().expect("the file became a draft");
        let lines = actions::lines(&world.handle, draft).await?;
        assert_eq!(
            (lines[0].name.as_str(), lines[0].net_kurus),
            ("Paper", 100_000)
        );
        let draft = actions::get(&world.handle, draft).await?;
        actions::confirm(&world.buyer, &draft.id, draft.version, Some(&order.row.id)).await?;
        assert_eq!(the_bill(&world).await?, (d("1000"), d("200"), "TRY".into()));
    }
    Ok(())
}
