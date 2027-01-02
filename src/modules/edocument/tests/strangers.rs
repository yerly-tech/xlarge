//! Files nobody here wrote: each is somebody's bill, and what is odd about one
//! neither hides it nor stops the ones behind it.

use serde_json::Value;
use xlarge_module_edocument::network::{self, Row};
use xlarge_module_edocument::peppol::{Participant, Received};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::peppol::{ready, waits};

/// A seller's bill as the norm has it: no UUID, and every amount with its
/// currency.
fn bill(seller: &str, tax: &str, number: &str, day: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
<cbc:ID>{number}</cbc:ID><cbc:IssueDate>{day}</cbc:IssueDate><cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>
<cac:AccountingSupplierParty><cac:Party><cac:PartyTaxScheme><cbc:CompanyID>{tax}</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme><cac:PartyLegalEntity><cbc:RegistrationName>{seller}</cbc:RegistrationName></cac:PartyLegalEntity></cac:Party></cac:AccountingSupplierParty>
<cac:TaxTotal><cbc:TaxAmount currencyID="EUR">20.00</cbc:TaxAmount></cac:TaxTotal>
<cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID="EUR">100.00</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal>
<cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity unitCode="C62">2</cbc:InvoicedQuantity><cbc:LineExtensionAmount currencyID="EUR">100.00</cbc:LineExtensionAmount><cac:Item><cbc:Name>A chair</cbc:Name></cac:Item></cac:InvoiceLine>
</Invoice>"#
    )
}

fn to(receiver: &str) -> Participant {
    Participant {
        scheme: "0088".into(),
        id: receiver.into(),
    }
}

/// One document at the network, from this address.
fn sent(id: &str, from: &str, receiver: &str, file: String) -> Received {
    Received {
        id: id.into(),
        sender: to(from),
        receiver: to(receiver),
        document_type: "invoice".into(),
        payload: file.into_bytes(),
        received_at: "2027-01-02T08:00:00Z".into(),
    }
}

async fn drafts(handle: &Handle) -> Result<Vec<Value>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, supplier_name, number, day, uuid, version
             FROM edocument_draft ORDER BY supplier_name, day",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn names(drafts: &[Value]) -> Vec<&str> {
    drafts
        .iter()
        .filter_map(|draft| draft["supplier_name"].as_str())
        .collect()
}

fn draft_of<'a>(rows: &'a [Row], document: &str) -> Option<&'a str> {
    rows.iter()
        .find(|row| row.document_id == document)
        .and_then(|row| row.draft.as_deref())
}

/// A Peppol file has no UUID. What makes two files one bill is the seller, the
/// number and the day, and never the number alone.
#[tokio::test]
async fn two_sellers_may_use_one_number() -> Result<()> {
    let handle = ready().await?;
    let (number, day) = ("2026-001", "2026-12-01");
    let here = "two-sellers";
    let north = bill("North", "DE111111111", number, day);
    waits(vec![
        sent("S-1", "north", here, north.clone()),
        sent(
            "S-2",
            "west",
            here,
            bill("West", "DE222222222", number, day),
        ),
        // The same file a second time, under another id of the network's.
        sent("S-3", "north", here, north),
        // The same number a year later.
        sent(
            "S-4",
            "north",
            here,
            bill("North", "DE111111111", number, "2027-12-01"),
        ),
        // One address that sends for two sellers.
        sent(
            "S-5",
            "office",
            here,
            bill("Upper", "DE333333333", number, day),
        ),
        sent(
            "S-6",
            "office",
            here,
            bill("Younger", "DE444444444", number, day),
        ),
    ]);
    let rows = network::receive_from(&handle, &to(here)).await?;
    assert_eq!(rows.len(), 6);
    let kept = drafts(&handle).await?;
    assert_eq!(
        names(&kept),
        ["North", "North", "Upper", "West", "Younger"],
        "{kept:?}"
    );
    assert!(kept.iter().all(|draft| draft["number"] == number));
    assert!(rows.iter().all(|row| row.draft.is_some()), "{rows:?}");
    assert_eq!(draft_of(&rows, "S-1"), draft_of(&rows, "S-3"));
    for other in ["S-2", "S-4", "S-5", "S-6"] {
        assert_ne!(draft_of(&rows, "S-1"), draft_of(&rows, other), "{other}");
    }
    assert_ne!(draft_of(&rows, "S-5"), draft_of(&rows, "S-6"));
    Ok(())
}

/// A draft kept when the number stood for the whole file is not touched: its
/// own file finds it, and another seller's with that number does not.
#[tokio::test]
async fn a_draft_kept_by_its_number_stays_the_one() -> Result<()> {
    let handle = ready().await?;
    handle
        .conn()
        .query(
            "CREATE edocument_draft:old SET supplier_name = 'North',
                 supplier_tax = 'DE111111111', number = '2026-001', day = '2026-12-01',
                 currency = 'EUR', net_kurus = 10000, vat_kurus = 2000, uuid = '2026-001'",
        )
        .await?
        .check()?;
    let before = drafts(&handle).await?;
    let here = "kept-by-number";
    waits(vec![
        sent(
            "K-1",
            "north",
            here,
            bill("North", "DE111111111", "2026-001", "2026-12-01"),
        ),
        sent(
            "K-2",
            "west",
            here,
            bill("West", "DE222222222", "2026-001", "2026-12-01"),
        ),
    ]);
    let rows = network::receive_from(&handle, &to(here)).await?;
    assert_eq!(draft_of(&rows, "K-1"), Some("old"));
    let after = drafts(&handle).await?;
    assert_eq!(names(&after), ["North", "West"]);
    assert_eq!(after[0], before[0]);
    Ok(())
}
