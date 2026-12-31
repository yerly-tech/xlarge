//! A price credit note (spec 178): amounts, never quantities. The open
//! balance falls by the note, the note stops at the invoice's total less
//! earlier notes, posting reverses revenue and output VAT, and the UBL-TR
//! file is type IADE with a BillingReference.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{
    At, Invoice, Issuing, NewInvoice, NewLine, PartnerFiscalChange,
};
use xlarge_module_invoice::{identity as fiscal, invoices, notes, posting, ubl};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
    customer: String,
    abroad: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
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
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "manager@example.com".into(),
            name: "Manager".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    let abroad = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(
            json!({ "name": "Rhein Labor GmbH", "kind": "customer", "city": "Cologne" }),
        )
        .expect("a partner"),
    )
    .await?
    .id;
    let found = fiscal::partner_fiscal(&handle, &abroad).await?;
    fiscal::set_partner_fiscal(
        &ctx,
        PartnerFiscalChange {
            id: abroad.clone(),
            version: found.version,
            e_invoice: None,
            e_despatch: None,
            e_profile: None,
            tax_office: None,
            country: Some("de".into()),
            fiscal_position: None,
        },
    )
    .await?;
    crate::filing::seller(&ctx).await?;
    Ok(World {
        handle,
        ctx,
        customer,
        abroad,
    })
}

async fn issued(world: &World, partner: &str, price: &str, vat: &str) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: partner.into(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d(price),
            discount: None,
            vat_code: vat.into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

/// A sale with one line for each withholding code, or none, and price.
async fn held(world: &World, lines: &[(Option<&str>, &str)]) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    for (code, net) in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d("1"),
                unit: None,
                unit_price: d(net),
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code: code.map(str::to_string),
            },
        )
        .await?;
    }
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

/// Goods sold abroad, with what their file needs.
async fn exported(world: &World, price: &str) -> Result<Invoice> {
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "BUFFER".into(),
            name: "pH 7 buffer".into(),
            barcode: None,
            customs_code: Some("382200000000".into()),
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    fiscal::set(
        &world.ctx,
        serde_json::from_value(json!({
            "legalName": "Acme Lab", "taxNumber": "1234567890", "city": "Istanbul",
            "district": "Kadikoy", "taxOffice": "Kozyatagi",
        }))
        .expect("an identity"),
    )
    .await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.abroad.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: Some("BUFFER".into()),
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: d(price),
            discount: None,
            vat_code: "KDV0".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let draft = xlarge_module_invoice::rounding::set_incoterm(
        &world.ctx,
        serde_json::from_value(json!({
            "id": draft.row.id, "version": draft.row.version,
            "incoterm": "CIF", "transportMode": "3",
        }))
        .expect("the terms"),
    )
    .await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

fn credit(invoice: &str, net: &str) -> notes::NewNote {
    notes::NewNote {
        invoice: invoice.into(),
        lines: vec![notes::NewNoteLine {
            position: 1,
            net: d(net),
        }],
        note: None,
        day: None,
        credit_note: None,
        id: None,
    }
}

async fn open_in_the_database(handle: &Handle, invoice: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "LET $owed = (SELECT VALUE owed FROM type::record('invoice', $id))[0];
             RETURN IF $owed > 0dec THEN $owed ELSE 0dec END;",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let open: Option<Decimal> = response.take(1).map_err(AppError::from)?;
    Ok(open.expect("an amount"))
}

async fn direct(handle: &Handle, statement: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(statement)
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

#[tokio::test]
async fn a_price_credit_lowers_what_is_open_and_stops_at_the_invoice() -> Result<()> {
    let world = ready().await?;
    let invoice = issued(&world, &world.customer, "100", "KDV20").await?;
    assert_eq!(invoice.open, d("120.00"));
    assert_eq!(invoice.row.number.as_deref(), Some("EAR2026000000001"));

    let note = notes::credit_note(&world.ctx, credit(&invoice.row.id, "50")).await?;
    assert_eq!(note.number, "EAR2026000000002");
    assert_eq!(note.direction, "credit");
    assert_eq!(note.net, d("50.00"));
    assert_eq!(note.vat, d("10.00"));
    assert_eq!(note.gross, d("60.00"));
    let written = serde_json::to_value(&note).expect("the note");
    assert!(
        written["lines"][0].get("qty").is_none(),
        "a price line stores no quantity: {written}"
    );

    let now = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(now.open, d("60.00"));
    assert_eq!(now.returned, d("0"));
    assert_eq!(
        open_in_the_database(&world.handle, &invoice.row.id).await?,
        d("60")
    );

    let seller = fiscal::get(&world.handle).await?;
    let xml = ubl::note_document(&note, &invoice, &seller);
    assert!(
        xml.contains("<cbc:InvoiceTypeCode>IADE</cbc:InvoiceTypeCode>"),
        "{xml}"
    );
    assert!(xml.contains("<cac:BillingReference>"), "{xml}");
    assert!(xml.contains("EAR2026000000001"), "{xml}");
    assert!(
        xml.contains(r#"<cbc:InvoicedQuantity unitCode="C62">1</cbc:InvoicedQuantity>"#),
        "UBL requires a quantity; the row still has none"
    );

    let posted = posting::to_post(&world.ctx, "Europe/Istanbul").await?;
    let posted_note = posted
        .iter()
        .find(|document| document.document == format!("note:{}", note.id))
        .expect("the note is posted");
    assert_eq!(posted_note.profile, "credit.price");
    assert_eq!(posted_note.net, d("50.00"));
    assert_eq!(posted_note.vat, d("10.00"));
    assert_eq!(posted_note.gross, d("60.00"));
    assert_eq!(posted_note.withheld, d("0"));
    assert!(posted.iter().all(|document| {
        document.profile != "return.cost" && document.profile != "delivery.cost"
    }));

    let too_much = notes::credit_note(&world.ctx, credit(&invoice.row.id, "60"))
        .await
        .expect_err("more than what the invoice has left");
    assert_eq!(too_much.code, "invoice.credit_exceeds_line");
    assert_eq!(
        invoices::get(&world.handle, &invoice.row.id).await?.open,
        d("60.00")
    );

    let rest = notes::credit_note(&world.ctx, credit(&invoice.row.id, "50")).await?;
    assert_eq!(rest.gross, d("60.00"));
    let cleared = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(cleared.open, d("0.00"));
    assert_eq!(
        open_in_the_database(&world.handle, &invoice.row.id).await?,
        d("0")
    );

    let over = direct(
        &world.handle,
        "LET $invoice = type::record('invoice', $id);
         LET $line = (SELECT VALUE id FROM invoice_line WHERE invoice = $invoice ORDER BY id LIMIT 1)[0];
         LET $written = (CREATE invoice_note SET
             invoice = $invoice, partner = $invoice.partner, direction = 'credit',
             number = 'EAR2026999999999', profile = 'earsiv', issued_on = '2026-09-30',
             created_by = $invoice.created_by RETURN AFTER)[0];
         CREATE invoice_note_line SET document = $written.id, invoice = $invoice,
             line = $line, net = 1dec;",
        &invoice.row.id,
    )
    .await;
    match over {
        Ok(()) => panic!("a direct credit past the invoice went through"),
        Err(err) => assert_eq!(err.code, "invoice.credit_exceeds_invoice"),
    }
    let kept = direct(
        &world.handle,
        "UPDATE type::record('invoice_note', $id) SET note = 'changed'",
        &note.id,
    )
    .await;
    match kept {
        Ok(()) => panic!("a price note was changed"),
        Err(err) => assert_eq!(err.code, "invoice.note_kept"),
    }

    let err = invoices::cancel(
        &world.ctx,
        At {
            id: invoice.row.id.clone(),
            version: cleared.row.version,
        },
    )
    .await
    .expect_err("a note stands against it");
    assert_eq!(err.code, "invoice.has_a_price_note");
    super::collections::controls(&world.ctx, &invoice.row.id, &[("cancel", false)]).await?;

    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let err = notes::credit_note(&world.ctx, credit(&draft.row.id, "1"))
        .await
        .expect_err("a draft has no price note");
    assert_eq!(err.code, "invoice.not_issued");
    Ok(())
}

#[tokio::test]
async fn an_export_price_credit_reverses_foreign_revenue() -> Result<()> {
    let world = ready().await?;
    let invoice = exported(&world, "80").await?;
    assert_eq!(invoice.row.profile.as_deref(), Some("export"));
    assert_eq!(invoice.open, d("80.00"));
    let note = notes::credit_note(&world.ctx, credit(&invoice.row.id, "30")).await?;
    assert!(note.number.starts_with("EXP2026"), "{}", note.number);
    assert_eq!(note.vat, d("0.00"));
    assert_eq!(
        invoices::get(&world.handle, &invoice.row.id).await?.open,
        d("50.00")
    );
    let posted = posting::to_post(&world.ctx, "Europe/Istanbul").await?;
    let posted_note = posted
        .iter()
        .find(|document| document.document == format!("note:{}", note.id))
        .expect("the note is posted");
    assert_eq!(posted_note.profile, "credit.price.abroad");
    assert_eq!(posted_note.net, d("30.00"));
    assert_eq!(posted_note.vat, d("0.00"));
    Ok(())
}

/// A debit note raises what is open, adds revenue, and does not raise the
/// credit cap. Turkey has no debit-note type, so the file is a SATIS invoice
/// with a note that names the original (spec 178).
#[tokio::test]
async fn a_price_debit_raises_what_is_open_and_leaves_the_credit_cap() -> Result<()> {
    let world = ready().await?;
    let invoice = issued(&world, &world.customer, "100", "KDV20").await?;
    assert_eq!(invoice.open, d("120.00"));

    let mut raising = credit(&invoice.row.id, "25");
    raising.note = Some("late interest".into());
    let note = notes::debit_note(&world.ctx, raising).await?;
    assert_eq!(note.number, "DBT2026000000001");
    assert_eq!(note.direction, "debit");
    assert_eq!(note.net, d("25.00"));
    assert_eq!(note.vat, d("5.00"));
    assert_eq!(note.gross, d("30.00"));
    let written = serde_json::to_value(&note).expect("the note");
    assert!(written["lines"][0].get("qty").is_none(), "{written}");
    assert_eq!(
        invoices::get(&world.handle, &invoice.row.id).await?.open,
        d("150.00")
    );
    assert_eq!(
        open_in_the_database(&world.handle, &invoice.row.id).await?,
        d("150")
    );

    let seller = fiscal::get(&world.handle).await?;
    let xml = ubl::note_document(&note, &invoice, &seller);
    assert!(
        xml.contains("<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode>"),
        "{xml}"
    );
    assert!(
        xml.contains("<cbc:Note>Debit note for invoice EAR2026000000001</cbc:Note>"),
        "{xml}"
    );
    assert!(xml.contains("<cbc:Note>late interest</cbc:Note>"), "{xml}");
    assert!(
        !xml.contains("<cac:BillingReference>"),
        "a SATIS debit note names the original in a note: {xml}"
    );

    let posted = posting::to_post(&world.ctx, "Europe/Istanbul").await?;
    let posted_note = posted
        .iter()
        .find(|document| document.document == format!("note:{}", note.id))
        .expect("the note is posted");
    assert_eq!(posted_note.profile, "debit.note");
    assert_eq!(posted_note.net, d("25.00"));
    assert_eq!(posted_note.vat, d("5.00"));
    assert_eq!(posted_note.withheld, d("0"));

    // The debit did not raise the cap: the whole original still fits, and
    // one kurus more does not.
    let whole = notes::credit_note(&world.ctx, credit(&invoice.row.id, "100")).await?;
    assert_eq!(whole.gross, d("120.00"));
    assert_eq!(
        invoices::get(&world.handle, &invoice.row.id).await?.open,
        d("30.00")
    );
    let too_much = notes::credit_note(&world.ctx, credit(&invoice.row.id, "1"))
        .await
        .expect_err("a debit does not raise the credit cap");
    assert_eq!(too_much.code, "invoice.credit_exceeds_line");
    Ok(())
}

#[tokio::test]
async fn an_export_price_debit_adds_foreign_revenue() -> Result<()> {
    let world = ready().await?;
    let invoice = exported(&world, "80").await?;
    let note = notes::debit_note(&world.ctx, credit(&invoice.row.id, "15")).await?;
    assert!(note.number.starts_with("DBT2026"), "{}", note.number);
    assert_eq!(note.vat, d("0.00"));
    assert_eq!(
        invoices::get(&world.handle, &invoice.row.id).await?.open,
        d("95.00")
    );
    let posted = posting::to_post(&world.ctx, "Europe/Istanbul").await?;
    let posted_note = posted
        .iter()
        .find(|document| document.document == format!("note:{}", note.id))
        .expect("the note is posted");
    assert_eq!(posted_note.profile, "debit.note.abroad");
    assert_eq!(posted_note.net, d("15.00"));
    assert_eq!(posted_note.vat, d("0.00"));
    Ok(())
}

/// A debit note is dated on the day the person chose and numbered from its
/// own series, so the sale's series is left where it was. It may name the
/// credit note it answers (spec 196).
#[tokio::test]
async fn a_debit_note_is_dated_and_numbered_on_its_own() -> Result<()> {
    let world = ready().await?;
    let invoice = issued(&world, &world.customer, "100", "KDV20").await?;
    assert_eq!(invoice.row.number.as_deref(), Some("EAR2026000000001"));
    let issued_credit = notes::credit_note(&world.ctx, credit(&invoice.row.id, "10")).await?;
    assert_eq!(issued_credit.number, "EAR2026000000002");

    let mut raising = credit(&invoice.row.id, "5");
    raising.day = Some("2025-12-15".into());
    raising.credit_note = Some(issued_credit.id.clone());
    raising.note = Some("price difference".into());
    let note = notes::debit_note(&world.ctx, raising).await?;
    assert_eq!(note.number, "DBT2025000000001");
    assert_eq!(note.issued_on, "2025-12-15");
    assert_eq!(note.origin_note.as_deref(), Some(issued_credit.id.as_str()));
    assert!(note.origin_note.is_some());
    let current = notes::debit_note(&world.ctx, credit(&invoice.row.id, "1")).await?;
    assert_eq!(current.number, "DBT2026000000001");

    let mut again = credit(&invoice.row.id, "1");
    again.day = Some("2025-12-20".into());
    let second = notes::debit_note(&world.ctx, again).await?;
    assert_eq!(second.number, "DBT2025000000002");
    assert!(second.origin_note.is_none());
    let next_current = notes::debit_note(&world.ctx, credit(&invoice.row.id, "1")).await?;
    assert_eq!(next_current.number, "DBT2026000000002");

    let mut bad_day = credit(&invoice.row.id, "1");
    bad_day.day = Some("tomorrow".into());
    let err = notes::debit_note(&world.ctx, bad_day)
        .await
        .expect_err("a debit note names a real day");
    assert_eq!(err.code, "invoice.bad_post_on");

    let mut bad_origin = credit(&invoice.row.id, "1");
    bad_origin.credit_note = Some(note.id.clone());
    let err = notes::debit_note(&world.ctx, bad_origin)
        .await
        .expect_err("a debit note does not name another debit");
    assert_eq!(err.code, "invoice.debit_needs_a_credit");

    let next = issued(&world, &world.customer, "20", "KDV20").await?;
    assert_eq!(next.row.number.as_deref(), Some("EAR2026000000003"));
    Ok(())
}

/// A note issued before the file's rules, and before a note withheld, keeps its
/// file byte for byte: it says nothing of the withholding of its sale. The
/// bytes are what the version before both wrote.
#[tokio::test]
async fn an_old_note_on_a_withheld_sale_keeps_its_file() -> Result<()> {
    let world = ready().await?;
    direct(
        &world.handle,
        "CREATE invoice_withholding SET code = '604', name = 'Half', fraction = 0.5dec;",
        "",
    )
    .await?;
    let sale = held(&world, &[(Some("604"), "100")]).await?;
    assert_eq!(sale.withheld, d("10.00"));
    let number = sale.row.number.clone().expect("a number");
    let seller = fiscal::get(&world.handle).await?;
    for (direction, kind, original) in [
        (
            "credit",
            "<cbc:InvoiceTypeCode>IADE</cbc:InvoiceTypeCode>".to_string(),
            format!(
                "<cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>{number}</cbc:ID><cbc:IssueDate>2026-09-30</cbc:IssueDate></cac:InvoiceDocumentReference></cac:BillingReference>"
            ),
        ),
        (
            "debit",
            format!(
                "<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode><cbc:Note>Debit note for invoice {number}</cbc:Note>"
            ),
            String::new(),
        ),
    ] {
        direct(
            &world.handle,
            &format!(
                "OPTION IMPORT;
                 DELETE invoice_note_line; DELETE invoice_note;
                 LET $sale = type::record('invoice', $id);
                 CREATE invoice_note:old SET invoice = $sale, partner = $sale.partner,
                     company = $sale.company, direction = '{direction}',
                     number = 'EAR2026000000009', profile = 'earsiv',
                     issued_on = '2026-09-30', created_by = app_user:owner;
                 CREATE invoice_note_line SET document = invoice_note:old, invoice = $sale,
                     line = (SELECT VALUE id FROM invoice_line WHERE invoice = $sale)[0],
                     net = 25dec;"
            ),
            &sale.row.id,
        )
        .await?;
        let note = notes::get(&world.handle, "old").await?;
        assert_eq!((note.file_rules.as_deref(), note.withheld), (None, d("0")));
        let kept = [
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">"#,
            r#"<cbc:UBLVersionID>2.1</cbc:UBLVersionID><cbc:CustomizationID>TR1.2</cbc:CustomizationID>"#,
            r#"<cbc:ProfileID>EARSIVFATURA</cbc:ProfileID><cbc:ID>EAR2026000000009</cbc:ID>"#,
            r#"<cbc:CopyIndicator>false</cbc:CopyIndicator>"#,
            r#"<cbc:UUID>00000000-0000-0000-0000-000000000000</cbc:UUID>"#,
            r#"<cbc:IssueDate>2026-09-30</cbc:IssueDate>"#,
            &kind,
            r#"<cbc:DocumentCurrencyCode>TRY</cbc:DocumentCurrencyCode><cbc:LineCountNumeric>1</cbc:LineCountNumeric>"#,
            &original,
            r#"<cac:AccountingSupplierParty>"#,
            r#"<cac:Party><cac:PartyIdentification><cbc:ID schemeID="VKN">1234567890</cbc:ID></cac:PartyIdentification><cac:PartyName><cbc:Name>Acme</cbc:Name></cac:PartyName><cac:PostalAddress><cbc:CityName></cbc:CityName><cac:Country><cbc:IdentificationCode>TR</cbc:IdentificationCode></cac:Country></cac:PostalAddress></cac:Party>"#,
            r#"</cac:AccountingSupplierParty><cac:AccountingCustomerParty>"#,
            r#"<cac:Party><cac:PartyIdentification><cbc:ID schemeID="VKN">1234567890</cbc:ID></cac:PartyIdentification><cac:PartyName><cbc:Name>Deniz Su</cbc:Name></cac:PartyName><cac:PostalAddress><cbc:StreetName>Kordon 1</cbc:StreetName><cbc:CityName>Izmir</cbc:CityName><cac:Country><cbc:IdentificationCode>TR</cbc:IdentificationCode></cac:Country></cac:PostalAddress></cac:Party>"#,
            r#"</cac:AccountingCustomerParty>"#,
            r#"<cac:TaxTotal>"#,
            r#"<cbc:TaxAmount currencyID="TRY">5.00</cbc:TaxAmount>"#,
            r#"<cac:TaxSubtotal><cbc:TaxableAmount currencyID="TRY">25.00</cbc:TaxableAmount><cbc:TaxAmount currencyID="TRY">5.00</cbc:TaxAmount><cbc:Percent>20</cbc:Percent><cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV</cbc:Name><cbc:TaxTypeCode>0015</cbc:TaxTypeCode></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>"#,
            r#"</cac:TaxTotal>"#,
            r#"<cac:LegalMonetaryTotal>"#,
            r#"<cbc:LineExtensionAmount currencyID="TRY">25.00</cbc:LineExtensionAmount>"#,
            r#"<cbc:TaxExclusiveAmount currencyID="TRY">25.00</cbc:TaxExclusiveAmount>"#,
            r#"<cbc:TaxInclusiveAmount currencyID="TRY">30.00</cbc:TaxInclusiveAmount>"#,
            r#"<cbc:PayableAmount currencyID="TRY">30.00</cbc:PayableAmount>"#,
            r#"</cac:LegalMonetaryTotal>"#,
            r#"<cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity unitCode="C62">1</cbc:InvoicedQuantity>"#,
            r#"<cbc:LineExtensionAmount currencyID="TRY">25.00</cbc:LineExtensionAmount>"#,
            r#"<cac:TaxTotal>"#,
            r#"<cbc:TaxAmount currencyID="TRY">5.00</cbc:TaxAmount>"#,
            r#"<cac:TaxSubtotal><cbc:TaxableAmount currencyID="TRY">25.00</cbc:TaxableAmount><cbc:TaxAmount currencyID="TRY">5.00</cbc:TaxAmount><cbc:Percent>20</cbc:Percent><cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV</cbc:Name><cbc:TaxTypeCode>0015</cbc:TaxTypeCode></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>"#,
            r#"</cac:TaxTotal>"#,
            r#"<cac:Item><cbc:Name>Analysis</cbc:Name></cac:Item><cac:Price>"#,
            r#"<cbc:PriceAmount currencyID="TRY">25.00</cbc:PriceAmount>"#,
            r#"</cac:Price></cac:InvoiceLine></Invoice>"#,
        ]
        .concat();
        assert_eq!(ubl::note_document(&note, &sale, &seller), kept);
    }
    Ok(())
}

/// The VAT subtotals of a file's head: each base with its tax.
fn vat_subtotals(xml: &str) -> Vec<(Decimal, Decimal)> {
    let (head, _) = xml.split_once("<cac:InvoiceLine>").expect("a line");
    let (_, rest) = head.split_once("<cac:TaxTotal>").expect("a tax total");
    let (total, _) = rest.split_once("</cac:TaxTotal>").expect("its end");
    let of = |part: &str, tag: &str| {
        let (_, rest) = part.split_once(&format!("<cbc:{tag} ")).expect("the tag");
        let (_, rest) = rest.split_once('>').expect("its value");
        d(rest.split_once('<').expect("its end").0)
    };
    total
        .split("<cac:TaxSubtotal>")
        .skip(1)
        .map(|part| (of(part, "TaxableAmount"), of(part, "TaxAmount")))
        .collect()
}

/// A note of a sale's every line, each for its whole net.
fn whole_note(sale: &Invoice) -> notes::NewNote {
    notes::NewNote {
        invoice: sale.row.id.clone(),
        lines: sale
            .lines
            .iter()
            .map(|line| notes::NewNoteLine {
                position: line.row.position,
                net: line.net,
            })
            .collect(),
        note: None,
        day: None,
        credit_note: None,
        id: None,
    }
}

/// Three lines of 0.03 have 0.01 of VAT each. A note issued on schema 42 added
/// them up in one subtotal, and stored no VAT on its lines: read again now it
/// is the same bytes. One issued today says them in two, each in the range.
#[tokio::test]
async fn a_note_of_the_schema_before_keeps_the_bytes_it_was_issued_with() -> Result<()> {
    let world = ready().await?;
    let sale = held(&world, &[(None, "0.03"); 3]).await?;
    let seller = fiscal::get(&world.handle).await?;
    for (direction, kind, original) in [
        (
            "credit",
            "<cbc:InvoiceTypeCode>IADE</cbc:InvoiceTypeCode>",
            concat!(
                r#"<cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>EAR2026000000001"#,
                r#"</cbc:ID><cbc:IssueDate>2026-09-30</cbc:IssueDate><cbc:DocumentTypeCode>IADE"#,
                r#"</cbc:DocumentTypeCode></cac:InvoiceDocumentReference></cac:BillingReference>"#
            ),
        ),
        (
            "debit",
            "<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode><cbc:Note>Debit note for invoice EAR2026000000001</cbc:Note>",
            "",
        ),
    ] {
        direct(
            &world.handle,
            &format!(
                "OPTION IMPORT;
                 DELETE invoice_note_line; DELETE invoice_note;
                 LET $sale = type::record('invoice', $id);
                 CREATE invoice_note:old SET invoice = $sale, partner = $sale.partner,
                     company = $sale.company, direction = '{direction}',
                     number = 'EAR2026000000009', profile = 'earsiv',
                     issued_on = '2026-09-30', file_rules = '2026-12',
                     created_by = app_user:owner;
                 FOR $line IN (SELECT VALUE id FROM invoice_line WHERE invoice = $sale) {{
                     CREATE invoice_note_line SET document = invoice_note:old, invoice = $sale,
                         line = $line, net = 0.03dec;
                 }};"
            ),
            &sale.row.id,
        )
        .await?;
        let note = notes::get(&world.handle, "old").await?;
        assert_eq!((note.lines.len(), note.vat), (3, d("0.03")));
        let xml = ubl::note_document(&note, &sale, &seller);
        assert_eq!(vat_subtotals(&xml), [(d("0.09"), d("0.03"))], "{direction}");
        // What the version before wrote. `line` is one of its three.
        let line = |number: usize| {
            [
                format!("<cac:InvoiceLine><cbc:ID>{number}</cbc:ID>").as_str(),
                r#"<cbc:InvoicedQuantity unitCode="C62">1</cbc:InvoicedQuantity>"#,
                r#"<cbc:LineExtensionAmount currencyID="TRY">0.03</cbc:LineExtensionAmount>"#,
                r#"<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">0.01</cbc:TaxAmount><cac:TaxSubtotal>"#,
                r#"<cbc:TaxableAmount currencyID="TRY">0.03</cbc:TaxableAmount>"#,
                r#"<cbc:TaxAmount currencyID="TRY">0.01</cbc:TaxAmount><cbc:Percent>20</cbc:Percent>"#,
                r#"<cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV</cbc:Name><cbc:TaxTypeCode>0015"#,
                r#"</cbc:TaxTypeCode></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>"#,
                r#"</cac:TaxTotal><cac:Item><cbc:Name>Analysis</cbc:Name></cac:Item><cac:Price>"#,
                r#"<cbc:PriceAmount currencyID="TRY">0.03</cbc:PriceAmount></cac:Price>"#,
                r#"</cac:InvoiceLine>"#,
            ]
            .concat()
        };
        // turkish-on-purpose: the country's name as the authority's file has it.
        let kept = [
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">"#,
            r#"<cbc:UBLVersionID>2.1</cbc:UBLVersionID><cbc:CustomizationID>TR1.2"#,
            r#"</cbc:CustomizationID><cbc:ProfileID>EARSIVFATURA</cbc:ProfileID>"#,
            r#"<cbc:ID>EAR2026000000009</cbc:ID><cbc:CopyIndicator>false</cbc:CopyIndicator>"#,
            r#"<cbc:UUID>00000000-0000-0000-0000-000000000000</cbc:UUID><cbc:IssueDate>2026-09-30"#,
            r#"</cbc:IssueDate>"#,
            kind,
            r#"<cbc:DocumentCurrencyCode>TRY</cbc:DocumentCurrencyCode><cbc:LineCountNumeric>3"#,
            r#"</cbc:LineCountNumeric>"#,
            original,
            r#"<cac:AccountingSupplierParty><cac:Party><cac:PartyIdentification>"#,
            r#"<cbc:ID schemeID="VKN">1234567890</cbc:ID></cac:PartyIdentification><cac:PartyName>"#,
            r#"<cbc:Name>Acme</cbc:Name></cac:PartyName><cac:PostalAddress>"#,
            r#"<cbc:CitySubdivisionName></cbc:CitySubdivisionName><cbc:CityName></cbc:CityName>"#,
            r#"<cac:Country><cbc:IdentificationCode>TR</cbc:IdentificationCode><cbc:Name>Türkiye"#,
            r#"</cbc:Name></cac:Country></cac:PostalAddress></cac:Party>"#,
            r#"</cac:AccountingSupplierParty><cac:AccountingCustomerParty><cac:Party>"#,
            r#"<cac:PartyIdentification><cbc:ID schemeID="VKN">1234567890</cbc:ID>"#,
            r#"</cac:PartyIdentification><cac:PartyName><cbc:Name>Deniz Su</cbc:Name>"#,
            r#"</cac:PartyName><cac:PostalAddress><cbc:StreetName>Kordon 1</cbc:StreetName>"#,
            r#"<cbc:CitySubdivisionName></cbc:CitySubdivisionName><cbc:CityName>Izmir"#,
            r#"</cbc:CityName><cac:Country><cbc:IdentificationCode>TR</cbc:IdentificationCode>"#,
            r#"<cbc:Name>Türkiye</cbc:Name></cac:Country></cac:PostalAddress></cac:Party>"#,
            r#"</cac:AccountingCustomerParty>"#,
            r#"<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">0.03</cbc:TaxAmount><cac:TaxSubtotal>"#,
            r#"<cbc:TaxableAmount currencyID="TRY">0.09</cbc:TaxableAmount>"#,
            r#"<cbc:TaxAmount currencyID="TRY">0.03</cbc:TaxAmount><cbc:Percent>20</cbc:Percent>"#,
            r#"<cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV</cbc:Name><cbc:TaxTypeCode>0015"#,
            r#"</cbc:TaxTypeCode></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>"#,
            r#"</cac:TaxTotal><cac:LegalMonetaryTotal>"#,
            r#"<cbc:LineExtensionAmount currencyID="TRY">0.09</cbc:LineExtensionAmount>"#,
            r#"<cbc:TaxExclusiveAmount currencyID="TRY">0.09</cbc:TaxExclusiveAmount>"#,
            r#"<cbc:TaxInclusiveAmount currencyID="TRY">0.12</cbc:TaxInclusiveAmount>"#,
            r#"<cbc:PayableAmount currencyID="TRY">0.12</cbc:PayableAmount>"#,
            r#"</cac:LegalMonetaryTotal>"#,
            &line(1),
            &line(2),
            &line(3),
            "</Invoice>",
        ]
        .concat();
        assert_eq!(xml, kept, "{direction}");
    }
    let today = notes::credit_note(&world.ctx, whole_note(&sale)).await?;
    let xml = ubl::note_document(&today, &sale, &seller);
    assert_eq!(
        vat_subtotals(&xml),
        [(d("0.06"), d("0.02")), (d("0.03"), d("0.01"))]
    );
    Ok(())
}

/// A debit's lines without VAT stand with ones that have some, in as many
/// subtotals as keep each within a kurus. A subtotal of theirs alone would be
/// asked for an exemption, so where the lines with VAT have no room for them
/// they stay in one.
#[tokio::test]
async fn a_debit_s_lines_without_vat_are_spread_over_the_ones_with_some() -> Result<()> {
    let world = ready().await?;
    let seller = fiscal::get(&world.handle).await?;
    let (five, two) = ((None, "0.05"), (None, "0.02"));
    for (lines, expected) in [
        (
            vec![five, five, two, two, two, two],
            vec![("0.09", "0.01"), ("0.09", "0.01")],
        ),
        (
            vec![two, two, two, two, five, five],
            vec![("0.09", "0.01"), ("0.09", "0.01")],
        ),
        // In the range together, so one is enough.
        (vec![five, five, two, two], vec![("0.14", "0.02")]),
        // One line with VAT, and room beside it for two of the four.
        (vec![five, two, two, two, two], vec![("0.13", "0.01")]),
    ] {
        let sale = held(&world, &lines).await?;
        let note = notes::debit_note(&world.ctx, whole_note(&sale)).await?;
        let xml = ubl::note_document(&note, &sale, &seller);
        let refused = xlarge_module_invoice::rules::broken(&xml)?;
        assert!(refused.is_empty(), "{refused:?} in {xml}");
        let expected: Vec<(Decimal, Decimal)> = expected
            .iter()
            .map(|&(base, tax)| (d(base), d(tax)))
            .collect();
        assert_eq!(vat_subtotals(&xml), expected, "{lines:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_price_note_rounds_withholding_per_line_before_grouping_by_code() -> Result<()> {
    let world = ready().await?;
    direct(
        &world.handle,
        "CREATE invoice_withholding SET code = '604', name = 'Half', fraction = 0.5dec;
         CREATE invoice_withholding SET code = '624', name = 'Fifth', fraction = 0.2dec;",
        "",
    )
    .await?;
    let taken = [
        (Some("604"), "0.05"),
        (Some("604"), "0.05"),
        (Some("624"), "100"),
        (None, "100"),
    ];
    let sale = held(&world, &taken).await?;
    let lines = (1..)
        .zip(taken)
        .map(|(position, (_, net))| notes::NewNoteLine {
            position,
            net: d(net),
        })
        .collect();
    let note = notes::credit_note(
        &world.ctx,
        notes::NewNote {
            invoice: sale.row.id.clone(),
            lines,
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    // Each half cent rounds up before the two lines are added.
    assert_eq!(note.withheld, d("4.02"));
    assert_eq!(note.lines[2].withholding_fraction, Some(d("0.2")));
    assert_eq!(note.lines[3].withholding_code, None);
    let xml = ubl::note_document(&note, &sale, &fiscal::get(&world.handle).await?);
    let head = xml.split("<cac:InvoiceLine>").next().expect("header");
    for code in ["604", "624"] {
        assert_eq!(
            head.matches(&format!("<cbc:TaxTypeCode>{code}</cbc:TaxTypeCode>"))
                .count(),
            1
        );
    }
    assert!(
        head.contains(r#"<cbc:PayableAmount currencyID="TRY">236.10</cbc:PayableAmount>"#),
        "{xml}"
    );
    let now = invoices::get(&world.handle, &sale.row.id).await?;
    assert_eq!((now.open, now.credit), (d("0"), d("0")));
    let err = notes::credit_note(&world.ctx, credit(&sale.row.id, "0.01"))
        .await
        .expect_err("line cap");
    assert_eq!(err.code, "invoice.credit_exceeds_line");
    Ok(())
}
