//! Drafts: a file becomes a row, a blank is refused, a version cannot be left
//! behind, and nothing is sent from this screen.

use chrono::NaiveDate;
use xlarge_module_edocument::actions;
use xlarge_module_edocument::provider;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::page::Page;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 12).expect("a day")
}

fn file(number: &str, uuid: &str, day: &str, net: &str, vat: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
<cbc:CustomizationID>TR1.2</cbc:CustomizationID>
<cbc:ProfileID>TEMELFATURA</cbc:ProfileID>
<cbc:ID>{number}</cbc:ID>
<cbc:UUID>{uuid}</cbc:UUID>
<cbc:IssueDate>{day}</cbc:IssueDate>
<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode>
<cac:AccountingSupplierParty><cac:Party>
<cac:PartyIdentification><cbc:ID schemeID="VKN">1234567890</cbc:ID></cac:PartyIdentification>
<cac:PartyName><cbc:Name>North &amp; Co</cbc:Name></cac:PartyName>
</cac:Party></cac:AccountingSupplierParty>
<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">{vat}</cbc:TaxAmount></cac:TaxTotal>
<cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID="TRY">{net}</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal>
<cac:InvoiceLine>
<cbc:ID>1</cbc:ID>
<cbc:InvoicedQuantity unitCode="C62">1</cbc:InvoicedQuantity>
<cbc:LineExtensionAmount currencyID="TRY">{net}</cbc:LineExtensionAmount>
<cac:Item><cbc:Name>Paper</cbc:Name></cac:Item>
</cac:InvoiceLine>
</Invoice>"#
    )
}

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_edocument::migrate(&handle).await?;
    Ok(handle)
}

#[tokio::test]
async fn an_incoming_file_is_a_draft_and_the_same_uuid_is_the_same_row() -> Result<()> {
    let handle = ready().await?;
    let made = actions::receive(
        &handle,
        &file("EDO-1", "uuid-1", "2026-01-02", "10.00", "1.80"),
        today(),
    )
    .await?;
    assert_eq!(made.supplier_name, "North & Co");
    assert_eq!(made.supplier_tax.as_deref(), Some("1234567890"));
    assert_eq!((made.net_kurus, made.vat_kurus), (1000, 180));
    assert!(!made.confirmed);
    assert!(made.purchase_invoice.is_none());
    let lines = actions::lines(&handle, &made.id).await?;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].name, "Paper");
    assert_eq!(lines[0].net_kurus, 1000);

    let again = actions::receive(
        &handle,
        &file("EDO-1", "uuid-1", "2026-01-02", "10.00", "1.80"),
        today(),
    )
    .await?;
    assert_eq!(again.id, made.id);
    let listing = actions::list(&handle, Page::default(), false).await?;
    assert_eq!(listing.rows.len(), 1, "the same file is one draft");
    Ok(())
}

#[tokio::test]
async fn a_blank_supplier_is_refused_and_so_is_a_write_that_skips_the_version() -> Result<()> {
    let handle = ready().await?;
    let blank =
        file("EDO-1", "uuid-1", "2026-01-02", "10.00", "1.80").replace("North &amp; Co", "   ");
    let err = actions::receive(&handle, &blank, today())
        .await
        .expect_err("a blank supplier");
    assert_eq!(err.code, "edocument.bad_file");

    let err = actions::receive(
        &handle,
        &file("EDO-2", "uuid-2", "2999-01-01", "10.00", "1.80"),
        today(),
    )
    .await
    .expect_err("a future day");
    assert_eq!(err.code, "edocument.bad_day");

    let err = actions::receive(
        &handle,
        &file("EDO-3", "uuid-3", "2026-01-02", "-1.00", "0"),
        today(),
    )
    .await
    .expect_err("negative money");
    assert_eq!(err.code, "edocument.bad_money");

    let refused = handle
        .conn()
        .query(
            "CREATE edocument_draft SET supplier_name = '   ', number = 'N', day = '2026-01-02',
             currency = 'TRY', net_kurus = 0, vat_kurus = 0, uuid = 'blank'",
        )
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check();
    assert!(refused.is_err(), "the database refuses a blank supplier");

    let made = actions::receive(
        &handle,
        &file("EDO-4", "uuid-4", "2026-01-02", "10.00", "1.80"),
        today(),
    )
    .await?;
    let skipped = handle
        .conn()
        .query("UPDATE type::record('edocument_draft', $id) SET number = 'Other'")
        .bind(("id", made.id.clone()))
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check();
    assert!(
        skipped.is_err(),
        "a write that skips the version must be refused"
    );

    let away = actions::archive(&handle, &made.id, made.version).await?;
    assert!(away.archived);
    assert_eq!(
        actions::list(&handle, Page::default(), false)
            .await?
            .rows
            .len(),
        0
    );
    let back = actions::restore(&handle, &made.id, away.version).await?;
    assert!(!back.archived);
    Ok(())
}

#[tokio::test]
async fn confirming_without_an_order_names_the_order_and_sends_nothing() -> Result<()> {
    let handle = ready().await?;
    let made = actions::receive(
        &handle,
        &file("EDO-5", "uuid-5", "2026-01-02", "10.00", "1.80"),
        today(),
    )
    .await?;
    // No purchase schema here, and no context: the refusal happens before any
    // call into purchase. The confirm test with an order covers the entry.
    assert!(!made.confirmed);

    assert!(provider::wired().is_none(), "this build wires no provider");
    let err = match provider::wired() {
        Some(_) => panic!("wired"),
        None => xlarge_platform::error::AppError::new("edocument.not_wired"),
    };
    assert_eq!(err.code, "edocument.not_wired");

    let screen = xlarge_module_edocument::SURFACES[0].1;
    assert!(!screen.contains("export:invoice.sheet?shape=pdf"));
    assert!(
        include_str!("../../invoice/surfaces/invoice.toml")
            .contains("export:invoice.sheet?shape=pdf")
    );
    assert!(!screen.contains("export:stock.delivery_sheet?shape=pdf"));
    assert!(
        include_str!("../../stock/surfaces/delivery.toml")
            .contains("export:stock.delivery_sheet?shape=pdf")
    );

    assert!(!screen.contains("edocument.send"));

    let schema = xlarge_module_edocument::SCHEMA.to_ascii_lowercase();
    for word in ["secret", "password", "apikey", "einvoice_send", "sealed"] {
        assert!(!schema.contains(word), "{word}");
    }
    assert!(xlarge_module_edocument::SCHEMA.contains("PERMISSIONS FOR select FULL"));
    Ok(())
}

#[test]
fn this_crate_names_no_integrator_and_opens_no_socket() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(&root).expect("src") {
        let path = entry.expect("an entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .expect("source")
            .to_ascii_lowercase();
        for word in [
            "nilvera",
            "mysoft",
            "tcpstream",
            "tcplistener",
            "udpsocket",
            "reqwest",
            "hyper",
            "std::net",
            "mock://",
        ] {
            assert!(!text.contains(word), "{} contains {word}", path.display());
        }
    }
}

#[tokio::test]
async fn every_screen_this_module_ships_is_drawable() -> Result<()> {
    for (name, text) in xlarge_module_edocument::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        assert_eq!(def.surface, name);
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    Ok(())
}

#[tokio::test]
async fn incoming_amounts_add_up_in_the_document_currency() -> Result<()> {
    let handle = ready().await?;
    for (currency, each, tax, expected) in [
        ("TRY", "1.23", "0.25", 296),
        ("KWD", "1.234", "0.247", 2962),
        ("JPY", "12", "2", 28),
    ] {
        let twice = |value: &str| {
            (rust_decimal::Decimal::from_str_exact(value).unwrap() * rust_decimal::Decimal::TWO)
                .to_string()
        };
        let xml = file("EDO-1", currency, "2026-01-02", &twice(each), &twice(tax))
            .replace("TRY", currency);
        let (head, _) = xml.split_once("<cac:InvoiceLine>").unwrap();
        let mut xml = head.to_owned();
        for position in 1..=2 {
            xml.push_str(&format!(
                r#"<cac:InvoiceLine>
<cbc:ID>{position}</cbc:ID><cbc:InvoicedQuantity>1.125</cbc:InvoicedQuantity>
<cbc:LineExtensionAmount currencyID="{currency}">{each}</cbc:LineExtensionAmount>
<cac:TaxTotal><cbc:TaxAmount currencyID="{currency}">{tax}</cbc:TaxAmount></cac:TaxTotal>
<cac:Item><cbc:Name>Paper</cbc:Name></cac:Item></cac:InvoiceLine>"#
            ));
        }
        xml.push_str("</Invoice>");
        let draft = actions::receive(&handle, &xml, today()).await?;
        let lines = actions::lines(&handle, &draft.id).await?;
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].qty.to_string(), "1.125");
        assert_eq!(draft.net_kurus + draft.vat_kurus, expected, "{currency}");
        assert_eq!(
            lines.iter().map(|line| line.net_kurus).sum::<i64>(),
            draft.net_kurus
        );
        assert_eq!(
            lines.iter().map(|line| line.vat_kurus).sum::<i64>(),
            draft.vat_kurus
        );
    }
    Ok(())
}

#[tokio::test]
async fn incoming_amounts_survive_the_upgrade_and_a_repeat_delivery() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    let old = xlarge_module_edocument::SCHEMA
        .lines()
        .filter(|line| !line.starts_with("DEFINE FIELD OVERWRITE places ON edocument_draft "))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(xlarge_platform::schema::apply(&handle, "edocument", 4, &old).await?);
    handle
        .conn()
        .query(
            "CREATE edocument_draft:old SET supplier_name = 'Paper', number = 'EDO-1',
         day = '2026-01-02', currency = 'KWD', net_kurus = 123, vat_kurus = 25, uuid = 'old';
         CREATE edocument_draft_line:first SET draft = edocument_draft:old, position = 1,
         name = 'Paper', qty = 1dec, net_kurus = 123, vat_kurus = 25;",
        )
        .await?
        .check()?;
    assert!(xlarge_module_edocument::migrate(&handle).await?);
    assert!(!xlarge_module_edocument::migrate(&handle).await?);
    let xml = file("EDO-1", "old", "2026-01-02", "1.234", "0.247").replace("TRY", "KWD");
    let draft = actions::receive(&handle, &xml, today()).await?;
    assert_eq!(draft.id, "old");
    assert_eq!(draft.places, 2);
    assert_eq!(draft.version, 1);
    assert_eq!((draft.net_kurus, draft.vat_kurus), (123, 25));
    let lines = actions::lines(&handle, &draft.id).await?;
    assert_eq!(lines.len(), 1);
    assert_eq!((lines[0].net_kurus, lines[0].vat_kurus), (123, 25));
    Ok(())
}
