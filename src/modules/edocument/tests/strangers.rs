//! Files nobody here wrote: each is somebody's bill, and what is odd about one
//! neither hides it nor stops the ones behind it.

use chrono::NaiveDate;
use serde_json::Value;
use xlarge_module_edocument::check::{self, read_incoming};
use xlarge_module_edocument::network::{self, Row};
use xlarge_module_edocument::peppol::{self, Participant, Received};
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

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, 2).expect("a day")
}

fn plain() -> String {
    bill("North", "DE111111111", "2026-001", "2026-12-01")
}

/// The same bill as the Turkish authority has it.
fn turkish() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
<cbc:CustomizationID>TR1.2</cbc:CustomizationID><cbc:ProfileID>TEMELFATURA</cbc:ProfileID><cbc:ID>ABC2026000000007</cbc:ID><cbc:UUID>uuid-stranger</cbc:UUID><cbc:IssueDate>2026-12-01</cbc:IssueDate><cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode>
<cac:AccountingSupplierParty><cac:Party><cac:PartyIdentification><cbc:ID schemeID="VKN">1234567890</cbc:ID></cac:PartyIdentification><cac:PartyName><cbc:Name>North</cbc:Name></cac:PartyName></cac:Party></cac:AccountingSupplierParty>
<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">20.00</cbc:TaxAmount></cac:TaxTotal>
<cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID="TRY">100.00</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal>
<cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity unitCode="C62">2</cbc:InvoicedQuantity><cbc:LineExtensionAmount currencyID="TRY">100.00</cbc:LineExtensionAmount><cac:AllowanceCharge><cbc:ChargeIndicator>false</cbc:ChargeIndicator><cbc:Amount currencyID="TRY">5.00</cbc:Amount></cac:AllowanceCharge><cac:Item><cbc:Name>A chair</cbc:Name></cac:Item></cac:InvoiceLine>
</Invoice>"#
        .into()
}

/// What no invoice comes to, and what is not a number: the largest the reader's
/// own decimal holds, one past the minor units kept, one past the decimal,
/// and words a number reader may take.
const NO_AMOUNTS: [&str; 7] = [
    "9999999999999999999999999999",
    "79228162514264337593543950335",
    "92233720368547758.08",
    "99999999999999999999999999999999999999999999",
    "NaN",
    "1_000.00",
    "1,000.00",
];

#[test]
fn an_amount_that_is_none_is_refused_with_a_word() {
    let (european, turkish) = (plain(), turkish());
    for amount in NO_AMOUNTS {
        for (at, field) in [
            (">100.00</cbc:TaxExclusiveAmount>", "net"),
            (">20.00</cbc:TaxAmount>", "vat"),
            (">100.00</cbc:LineExtensionAmount>", "net"),
        ] {
            let (_, tag) = at.split_once("</").expect("a tag");
            let said = format!(">{amount}</{tag}");
            let odd = european.replace(at, &said);
            assert_ne!(odd, european);
            let refused = peppol::draft(&odd).expect_err(amount);
            assert_eq!(refused.code, "edocument.peppol_bad_file", "{amount} {tag}");
            assert_eq!(refused.field.as_deref(), Some("money"), "{amount} {tag}");

            let odd = turkish.replace(at, &said);
            assert_ne!(odd, turkish);
            let refused = read_incoming(&odd, today()).expect_err(amount);
            assert_eq!(refused.code, "edocument.bad_money", "{amount} {tag}");
            assert_eq!(refused.field.as_deref(), Some(field), "{amount} {tag}");
        }
    }
}

/// One file that cannot be read is kept as a document with no draft, and the
/// bill behind it arrives. So is one the network's own record cannot be made of.
#[tokio::test]
async fn a_file_that_cannot_be_read_stops_nothing() -> Result<()> {
    let handle = ready().await?;
    let here = "behind-a-bad-file";
    let mut waiting: Vec<Received> = NO_AMOUNTS
        .iter()
        .enumerate()
        .map(|(at, amount)| {
            let odd = plain().replace(">100.00</cbc:TaxEx", &format!(">{amount}</cbc:TaxEx"));
            sent(&format!("N-{at}"), "north", here, odd)
        })
        .collect();
    waiting.push(sent("N-text", "north", here, "not a file".into()));
    waiting.push(Received {
        payload: vec![0xff, 0xfe, 0x00],
        ..sent("N-bytes", "north", here, String::new())
    });
    waiting.push(sent("N-good", "north", here, plain()));
    waits(waiting);
    let rows = network::receive_from(&handle, &to(here)).await?;
    assert_eq!(rows.len(), NO_AMOUNTS.len() + 3);
    for row in &rows {
        let good = row.document_id == "N-good";
        assert_eq!(row.draft.is_some(), good, "{}", row.document_id);
    }
    assert_eq!(names(&drafts(&handle).await?), ["North"]);
    Ok(())
}

/// A document no row can be made of is said, after the ones behind it are kept.
#[tokio::test]
async fn a_document_with_no_sender_stops_nothing() -> Result<()> {
    let handle = ready().await?;
    let here = "behind-nobody";
    waits(vec![
        sent("Z-1", "", here, plain()),
        sent(
            "Z-2",
            "west",
            here,
            bill("West", "DE222222222", "7", "2026-12-01"),
        ),
    ]);
    assert!(network::receive_from(&handle, &to(here)).await.is_err());
    let screen = network::screen(&handle).await?;
    assert_eq!(screen.documents.len(), 1);
    assert_eq!(screen.documents[0].document_id, "Z-2");
    assert!(screen.documents[0].draft.is_some());
    Ok(())
}

/// A name and an amount as they may be written, and what any reader of XML
/// makes of them.
#[test]
fn a_text_is_read_as_any_reader_reads_it() -> Result<()> {
    for (written, read) in [
        ("M&#252;ller", "M\u{fc}ller"),
        ("M&#xFC;ller", "M\u{fc}ller"),
        ("M&#x000fc;ller &#x1F4A1;", "M\u{fc}ller \u{1f4a1}"),
        ("<![CDATA[Acme]]>", "Acme"),
        ("<![CDATA[A & B <i>]]> &amp; C", "A & B <i> & C"),
        ("<![CDATA[&#65;]]>", "&#65;"),
        ("Ac<!-- <Name>no</Name> & -->me", "Acme"),
        ("Ac<?note > ?>me", "Acme"),
        ("&amp;#65; &amp;lt;", "&#65; &lt;"),
        ("\r\n  North\r\nMill ", "North\nMill"),
        // Nobody defined it, or it is no letter: it stays as it was typed.
        ("Mill&nbsp;North", "Mill&nbsp;North"),
        ("A&#0;B&#xD800;C&#x110000;", "A&#0;B&#xD800;C&#x110000;"),
        (
            "A&#;B&#x;C&#99999999999;D&#12a;",
            "A&#;B&#x;C&#99999999999;D&#12a;",
        ),
        ("R&D; R & D", "R&D; R & D"),
    ] {
        let european = plain().replace(">North<", &format!(">{written}<"));
        assert_eq!(peppol::draft(&european)?.supplier_name, read, "{written}");
        let of = turkish().replace(">North<", &format!(">{written}<"));
        assert_eq!(
            read_incoming(&of, today())?.supplier_name,
            read,
            "{written}"
        );
        let chair = plain().replace(">A chair<", &format!(">{written}<"));
        assert_eq!(peppol::draft(&chair)?.lines[0].name, read, "{written}");
    }
    for (written, minor) in [
        ("<![CDATA[250.50]]>", 25_050),
        ("25<!-- thousand -->0.50", 25_050),
        ("&#50;50.5&#x30;", 25_050),
    ] {
        let said = format!(">{written}</cbc:TaxExclusiveAmount>");
        let european = plain().replace(">100.00</cbc:TaxExclusiveAmount>", &said);
        assert_eq!(peppol::draft(&european)?.net_kurus, minor, "{written}");
        let of = turkish().replace(">100.00</cbc:TaxExclusiveAmount>", &said);
        assert_eq!(read_incoming(&of, today())?.net_kurus, minor, "{written}");
    }
    // What is not read is not a number either.
    for written in ["1&nbsp;000.00", "1<b/>0", "&#0;"] {
        let said = format!(">{written}</cbc:TaxExclusiveAmount>");
        let european = plain().replace(">100.00</cbc:TaxExclusiveAmount>", &said);
        assert!(peppol::draft(&european).is_err(), "{written}");
    }
    // An attribute is a text too.
    let of = turkish().replace(r#"schemeID="VKN""#, r#"schemeID="&#86;KN""#).replace(
        "<cac:PartyIdentification>",
        r#"<cac:PartyIdentification><cbc:ID schemeID="MERSISNO">1</cbc:ID></cac:PartyIdentification><cac:PartyIdentification>"#,
    );
    let read = read_incoming(&of, today())?;
    assert_eq!(read.supplier_tax.as_deref(), Some("1234567890"));
    Ok(())
}

/// Neither the authority nor the network sends a DOCTYPE, and what stands in
/// one may look like an invoice.
#[test]
fn a_file_with_a_doctype_is_refused() {
    for doctype in [
        r#"<!DOCTYPE Invoice>"#.to_string(),
        r#"<!doctype Invoice SYSTEM "x.dtd">"#.to_string(),
        format!(
            r#"<!DOCTYPE Invoice [<!ENTITY a ">{}">]>"#,
            plain().replace("North", "Nobody").replace('"', "'")
        ),
        r#"<!DOCTYPE Invoice [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;">]>"#.to_string(),
    ] {
        let before = |file: &str| file.replacen("<Invoice ", &format!("{doctype}<Invoice "), 1);
        let refused = peppol::draft(&before(&plain())).expect_err(&doctype);
        assert_eq!(refused.code, "edocument.peppol_bad_file");
        let refused = read_incoming(&before(&turkish()), today()).expect_err(&doctype);
        assert_eq!(refused.code, "edocument.bad_file");
        let refused = check::check(&before(&turkish())).expect_err(&doctype);
        assert_eq!(refused.code, "edocument.bad_file");
    }
    // Nor is a second invoice after the first a file.
    let one = turkish();
    let (_, bare) = one.split_once("?>").expect("a head");
    let refused = read_incoming(&format!("{one}{bare}"), today()).expect_err("two");
    assert_eq!(refused.code, "edocument.bad_file");
    // The word in a text or a comment is no DOCTYPE.
    let said = plain()
        .replace(">North<", "><![CDATA[<!DOCTYPE a>]]><")
        .replacen("<Invoice ", "<!-- <!DOCTYPE a> --><Invoice ", 1);
    assert_eq!(
        peppol::draft(&said).expect("a bill").supplier_name,
        "<!DOCTYPE a>"
    );
}

/// The network's envelope has the invoice beside its header, and the Turkish
/// authority's has it in a package. It is found there and nowhere else.
#[test]
fn an_invoice_is_found_in_its_envelope() -> Result<()> {
    let bare = |file: String| file.split_once("?>").expect("a head").1.to_string();
    let envelope = |inside: &str| {
        format!(
            r#"<?xml version="1.0"?><sh:StandardBusinessDocument xmlns:sh="http://www.unece.org/cefact/namespaces/StandardBusinessDocumentHeader"><sh:StandardBusinessDocumentHeader><sh:HeaderVersion>1.0</sh:HeaderVersion><sh:DocumentIdentification><sh:Type>Invoice</sh:Type></sh:DocumentIdentification></sh:StandardBusinessDocumentHeader>{inside}</sh:StandardBusinessDocument>"#
        )
    };
    let package = |inside: &str| {
        envelope(&format!(
            r#"<ef:Package xmlns:ef="http://www.efatura.gov.tr/package-namespace"><Elements><ElementType>INVOICE</ElementType><ElementCount>1</ElementCount><ElementList>{inside}</ElementList></Elements></ef:Package>"#
        ))
    };
    let (european, of) = (bare(plain()), bare(turkish()));
    for wrapped in [envelope(&european), package(&european)] {
        assert_eq!(peppol::draft(&wrapped)?, peppol::draft(&european)?);
    }
    for wrapped in [envelope(&of), package(&of)] {
        assert_eq!(
            read_incoming(&wrapped, today())?,
            read_incoming(&of, today())?
        );
    }

    // Somewhere else in the file it is not the file's invoice.
    let elsewhere = [
        format!("<Folder>{of}</Folder>"),
        envelope(&format!("<Attachment>{of}</Attachment>")),
        envelope("").replace("<sh:Type>Invoice</sh:Type>", &of),
        envelope(""),
    ];
    for file in elsewhere {
        let refused = read_incoming(&file, today()).expect_err(&file);
        assert_eq!(refused.code, "edocument.bad_file");
        assert!(peppol::draft(&file).is_err());
    }
    // The authority's package may hold many. One of them is not the file.
    let two = package(&format!("{of}{of}"));
    let refused = read_incoming(&two, today()).expect_err("two invoices");
    assert_eq!(refused.code, "edocument.many_invoices");
    assert!(peppol::draft(&package(&format!("{european}{european}"))).is_err());
    Ok(())
}

/// The company a file is addressed to is found in the envelope too, whatever
/// letters the sender has for the two namespaces.
#[tokio::test]
async fn a_buyer_is_read_with_any_prefix() -> Result<()> {
    let handle = ready().await?;
    handle
        .conn()
        .query("CREATE company:south SET name = 'South', tax_number = '2222222228'")
        .await?
        .check()?;
    let buyer = r#"<cac:AccountingCustomerParty><cac:Party><cac:PartyTaxScheme><cbc:CompanyID>2222222228</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme></cac:Party></cac:AccountingCustomerParty><cac:TaxTotal>"#;
    let named = |number: &str| {
        bill("North", "DE111111111", number, "2026-12-01").replacen("<cac:TaxTotal>", buyer, 1)
    };
    let other = named("B-2").replace("cac:", "a:").replace("cbc:", "b:");
    let none = named("B-3").replace("cac:", "").replace("cbc:", "");
    let here = "any-prefix";
    waits(vec![
        sent("B-1", "north", here, named("B-1")),
        sent("B-2", "north", here, other),
        sent("B-3", "north", here, none),
    ]);
    network::receive_from(&handle, &to(here)).await?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM account_peppol ORDER BY document_id")
        .await?;
    let companies: Vec<String> = response.take(0)?;
    assert_eq!(companies, ["south", "south", "south"]);
    Ok(())
}

/// A line's discount is not kept, so one that says nothing, or is a charge
/// written below zero, does not cost the whole bill.
#[test]
fn an_empty_or_negative_line_discount_is_no_refusal() -> Result<()> {
    for written in ["", " ", "-5.00", "-0.00"] {
        let of = turkish().replace(">5.00</cbc:Amount>", &format!(">{written}</cbc:Amount>"));
        let read = read_incoming(&of, today())?;
        assert_eq!(read.lines[0].discount_kurus, 0, "{written}");
        assert_eq!(read.lines[0].net_kurus, 10_000);
    }
    let of = turkish().replace(">5.00</cbc:Amount>", ">five</cbc:Amount>");
    let refused = read_incoming(&of, today()).expect_err("no number");
    assert_eq!(refused.code, "edocument.bad_money");
    assert_eq!(refused.field.as_deref(), Some("discount"));
    Ok(())
}

/// The largest file there is: what the network may answer at once, and what the
/// door takes as an action, are both this many bytes. Whatever it is filled
/// with, it is read to its end or refused, in a time that grows with its size
/// and not with its square. Each shape here is under two seconds in a debug
/// build; one that went wrong would take minutes.
#[test]
fn the_largest_file_of_any_shape_is_read_to_its_end() {
    let most = xlarge_platform::egress::MOST_BYTES;
    let filled = |one: &str, before: &str| {
        let file = plain();
        let many = one.repeat((most - file.len()) / one.len());
        file.replacen(before, &format!("{many}{before}"), 1)
    };
    let deep = (most - plain().len()) / "<a></a>".len();
    let deep = ["<a>".repeat(deep), "</a>".repeat(deep)].concat();
    for (shape, file, lines) in [
        ("empty elements", filled("<a/>", "<cac:TaxTotal>"), Some(1)),
        (
            "empty elements in a line",
            filled("<a/>", "<cac:Item>"),
            Some(1),
        ),
        (
            "empty lines",
            filled("<InvoiceLine/>", "<cac:InvoiceLine>"),
            Some(149_000),
        ),
        (
            "one in another",
            plain().replacen("<cac:TaxTotal>", &format!("{deep}<cac:TaxTotal>"), 1),
            Some(1),
        ),
        ("never closed", filled("<a>", "<cac:TaxTotal>"), None),
        (
            "comments never closed",
            filled("<!--", "<cac:TaxTotal>"),
            None,
        ),
        ("comments in a name", filled("<!---->", "North<"), Some(1)),
        ("entities never closed", filled("&#0", "North<"), Some(1)),
        ("attributes", filled(" a=''", " currencyID"), Some(1)),
    ] {
        assert!(
            file.len() > most - 20 && file.len() <= most,
            "{shape}: {}",
            file.len()
        );
        let read = peppol::draft(&file).ok().map(|drafted| drafted.lines.len());
        match lines {
            Some(least) => assert!(read.is_some_and(|read| read >= least), "{shape}: {read:?}"),
            None => assert_eq!(read, None, "{shape}"),
        }
    }
}
