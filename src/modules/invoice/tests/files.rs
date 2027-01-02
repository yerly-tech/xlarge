//! Invoice files beside UBL-TR (spec 191). Each format is written from an
//! issued invoice, read back, and checked against the sample pinned beside
//! this file. No network.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::files::{self, Kind};
use xlarge_module_invoice::model::{IdentityChange, Invoice, Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::{identity as fiscal, invoices, tax_engine};
use xlarge_platform::error::Result;

use super::rules::ready;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

/// The five files of one issued lira invoice match what was issued, and the
/// Factur-X PDF carries that CII file under the Factur-X name.
#[tokio::test]
async fn the_invoice_files_round_trip_against_the_sample() -> Result<()> {
    let world = ready().await?;
    fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({
            "legalName": "ACME", "taxNumber": "1234567890",
            "address": "Ataturk Cad. 12", "city": "ANKARA",
        }))
        .expect("an identity"),
    )
    .await?;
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
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let seller = fiscal::get(&world.handle).await?;
    assert_eq!(invoice.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(invoice.gross - invoice.withheld, d("120.00"));

    let peppol = files::written(&world.handle, &invoice, &seller, Kind::Peppol).await?;
    let x_ubl = files::written(&world.handle, &invoice, &seller, Kind::XrechnungUbl).await?;
    let cii = files::written(&world.handle, &invoice, &seller, Kind::Cii).await?;
    let x_cii = files::written(&world.handle, &invoice, &seller, Kind::XrechnungCii).await?;
    let factur = files::written(&world.handle, &invoice, &seller, Kind::FacturX).await?;

    for (kind, xml) in [(Kind::Peppol, &peppol), (Kind::XrechnungUbl, &x_ubl)] {
        let back = files::read_ubl(xml).unwrap_or_else(|| panic!("ubl {xml}"));
        assert_eq!(back.number, "EAR2026000000001");
        assert_eq!(back.currency, "TRY");
        assert_eq!(back.payable, "120.00");
        assert_eq!(back.seller, "ACME");
        assert_eq!(back.buyer, "Deniz Su");
        assert_eq!(back.marker, files::marker(kind));
        assert_eq!(xml, &files::document(&invoice, &seller, None, None, kind));
    }
    for (kind, xml) in [
        (Kind::Cii, &cii),
        (Kind::XrechnungCii, &x_cii),
        (Kind::FacturX, &factur),
    ] {
        let back = files::read_cii(xml).unwrap_or_else(|| panic!("cii {xml}"));
        assert_eq!(back.number, "EAR2026000000001");
        assert_eq!(back.currency, "TRY");
        assert_eq!(back.payable, "120.00");
        assert_eq!(back.seller, "ACME");
        assert_eq!(back.buyer, "Deniz Su");
        assert_eq!(back.marker, files::marker(kind));
        assert_eq!(xml, &files::document(&invoice, &seller, None, None, kind));
    }

    assert!(peppol.contains(files::PEPPOL_CUSTOMIZATION));
    assert!(peppol.contains(files::BILLING_PROFILE));
    assert!(!peppol.contains("BuyerReference"));
    assert!(x_ubl.contains("<cbc:BuyerReference>1234567890</cbc:BuyerReference>"));
    assert!(x_ubl.contains(files::XRECHNUNG_CUSTOMIZATION));
    assert!(cii.contains(files::CII_GUIDELINE));
    assert!(!cii.contains("BuyerReference"));
    assert!(x_cii.contains("<ram:BuyerReference>1234567890</ram:BuyerReference>"));
    assert!(factur.contains(files::FACTURX_GUIDELINE));
    assert!(factur.contains(r#"<ram:TypeCode>380</ram:TypeCode>"#));
    assert!(peppol.contains("Analysis"));
    assert!(peppol.contains("TR1234567890"));
    assert!(peppol.contains(r#"<cbc:PaymentMeansCode>1</cbc:PaymentMeansCode>"#));

    let with_gln = files::document(
        &invoice,
        &seller,
        Some("8690000000017"),
        Some("8690000000024"),
        Kind::Peppol,
    );
    assert!(with_gln.contains(r#"<cbc:EndpointID schemeID="0088">8690000000017</cbc:EndpointID>"#));
    assert!(with_gln.contains(r#"<cbc:EndpointID schemeID="0088">8690000000024</cbc:EndpointID>"#));
    let mut named = seller.clone();
    named.legal_name = Some("A&B".into());
    assert!(
        files::document(&invoice, &named, None, None, Kind::Cii)
            .contains("<ram:Name>A&amp;B</ram:Name>")
    );
    let mut credit = invoice.clone();
    credit.row.kind = "return".into();
    credit.row.refers_to_number = Some("SUP-9".into());
    credit.row.refers_to_date = Some("2026-09-01".into());
    let credit_cii = files::document(&credit, &seller, None, None, Kind::Cii);
    assert!(credit_cii.contains("<ram:TypeCode>381</ram:TypeCode>"));
    assert!(credit_cii.contains("<ram:IssuerAssignedID>SUP-9</ram:IssuerAssignedID>"));

    let pdf = files::facturx_pdf(&world.handle, &invoice, &seller).await?;
    assert!(pdf.starts_with(b"%PDF-"), "a pdf");
    // Set in the product's own fonts, and in no other (xlarge_platform::fonts).
    let embedded = xlarge_platform::fonts::embedded_in(&pdf).expect("lopdf opens the pdf");
    assert!(!embedded.is_empty(), "the page embeds no font at all");
    assert_eq!(
        xlarge_platform::fonts::outside_the_set(&pdf).expect("lopdf opens the pdf"),
        Vec::<String>::new(),
        "embedded: {embedded:?}"
    );
    let opened = files::read_facturx(&pdf).expect("the attachment opens");
    assert_eq!(opened.relationship, "Alternative");
    assert_eq!(opened.xml, factur);
    assert!(
        opened
            .xmp
            .contains("urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#")
    );
    assert!(
        opened
            .xmp
            .contains("<fx:DocumentFileName>factur-x.xml</fx:DocumentFileName>")
    );
    assert!(
        opened
            .xmp
            .contains("<fx:DocumentType>INVOICE</fx:DocumentType>")
    );
    assert!(opened.xmp.contains("<fx:Version>1.0</fx:Version>"));
    assert!(
        opened
            .xmp
            .contains("<fx:ConformanceLevel>EN 16931</fx:ConformanceLevel>")
    );
    assert!(opened.xmp.contains("pdfaid"), "the pdf/a metadata stays");

    let pinned = [
        sample("peppol.xml", &peppol),
        sample("cii.xml", &cii),
        sample("xrechnung-ubl.xml", &x_ubl),
        sample("xrechnung-cii.xml", &x_cii),
        sample("factur-x.xml", &factur),
    ];
    assert!(
        pinned.iter().all(|ready| *ready),
        "a sample was written for review"
    );
    Ok(())
}

/// A Leitweg-ID, SEPA means 58, and each Peppol scheme, checked on the file.
/// A partner's account is never the seller's, even one carrying the seller's
/// tax number.
#[tokio::test]
async fn a_stored_address_a_leitweg_and_a_sepa_account_are_in_the_file() -> Result<()> {
    let world = ready().await?;
    fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({
            "legalName": "ACME", "taxNumber": "1234567890",
            "address": "Ataturk Cad. 12", "city": "ANKARA",
        }))
        .expect("an identity"),
    )
    .await?;
    let partner = xlarge_module_partners::actions::get(&world.handle, &world.customer).await?;
    xlarge_module_partners::actions::update(
        &world.handle,
        &partner.id,
        xlarge_module_partners::model::PartnerEdit {
            version: partner.version,
            leitweg_id: Some(Some("04011000-12345-03".into())),
            endpoint_scheme: Some(Some("0204".into())),
            endpoint_id: Some(Some("04011000-12345-03".into())),
            ..xlarge_module_partners::model::PartnerEdit::default()
        },
    )
    .await?;
    xlarge_module_partners::depth::add_bank(
        &world.handle,
        xlarge_module_partners::model::NewPartnerBank {
            partner: partner.id,
            iban: "DE89370400440532013000".into(),
            holder: Some("ACME".into()),
            bic: Some("COBADEFFXXX".into()),
        },
    )
    .await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: Some("a note that loses to the Leitweg-ID".into()),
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
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let seller = fiscal::get(&world.handle).await?;
    let ubl = files::written(&world.handle, &invoice, &seller, Kind::XrechnungUbl).await?;
    assert!(
        ubl.contains("<cbc:BuyerReference>04011000-12345-03</cbc:BuyerReference>"),
        "{ubl}"
    );
    // The customer carries the seller's tax number and an account. That
    // account is still not the seller's: the invoice
    // was issued with no company account, so its file names none.
    assert!(
        ubl.contains("<cbc:PaymentMeansCode>1</cbc:PaymentMeansCode>"),
        "{ubl}"
    );
    assert!(!ubl.contains("DE89370400440532013000"), "{ubl}");
    assert!(!ubl.contains("COBADEFFXXX"), "{ubl}");
    assert!(
        ubl.contains(r#"<cbc:EndpointID schemeID="0204">04011000-12345-03</cbc:EndpointID>"#),
        "{ubl}"
    );
    let cii = files::written(&world.handle, &invoice, &seller, Kind::XrechnungCii).await?;
    assert!(
        cii.contains("<ram:BuyerReference>04011000-12345-03</ram:BuyerReference>"),
        "{cii}"
    );
    assert!(!cii.contains("<ram:TypeCode>58</ram:TypeCode>"), "{cii}");
    assert!(!cii.contains("DE89370400440532013000"), "{cii}");
    assert!(!cii.contains("COBADEFFXXX"), "{cii}");

    // The account copied at issue is written as SEPA means 58.
    let sepa = files::FileExtras {
        supplier: None,
        customer: None,
        iban: Some("DE89370400440532013000"),
        bic: Some("COBADEFFXXX"),
        buyer_reference: None,
    };
    let sepa_ubl = files::with_parties(&invoice, &seller, &sepa, Kind::XrechnungUbl);
    assert!(
        sepa_ubl.contains("<cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>"),
        "{sepa_ubl}"
    );
    assert!(
        sepa_ubl.contains("<cbc:ID>DE89370400440532013000</cbc:ID>"),
        "{sepa_ubl}"
    );
    assert!(
        sepa_ubl.contains("<cbc:ID>COBADEFFXXX</cbc:ID>"),
        "{sepa_ubl}"
    );
    let sepa_cii = files::with_parties(&invoice, &seller, &sepa, Kind::XrechnungCii);
    assert!(
        sepa_cii.contains("<ram:TypeCode>58</ram:TypeCode>"),
        "{sepa_cii}"
    );
    assert!(
        sepa_cii.contains("<ram:IBANID>DE89370400440532013000</ram:IBANID>"),
        "{sepa_cii}"
    );
    assert!(
        sepa_cii.contains("<ram:BICID>COBADEFFXXX</ram:BICID>"),
        "{sepa_cii}"
    );
    assert!(
        cii.contains(r#"<ram:GlobalID schemeID="0204">04011000-12345-03</ram:GlobalID>"#),
        "{cii}"
    );

    let samples = [
        ("0088", "8690000000017"),
        ("0106", "12345678"),
        ("0208", "0123456749"),
        ("9952", "1234567890"),
    ];
    for (scheme, id) in samples {
        let xml = files::with_parties(
            &invoice,
            &seller,
            &files::FileExtras {
                supplier: Some(files::PartyAddress { scheme, id }),
                customer: Some(files::PartyAddress { scheme, id }),
                iban: None,
                bic: None,
                buyer_reference: None,
            },
            Kind::Peppol,
        );
        let endpoint = format!(r#"<cbc:EndpointID schemeID="{scheme}">{id}</cbc:EndpointID>"#);
        assert!(xml.contains(&endpoint), "{xml}");
        assert!(
            xml.contains("<cbc:PaymentMeansCode>1</cbc:PaymentMeansCode>"),
            "{xml}"
        );
        let cii = files::with_parties(
            &invoice,
            &seller,
            &files::FileExtras {
                supplier: Some(files::PartyAddress { scheme, id }),
                customer: None,
                iban: None,
                bic: None,
                buyer_reference: None,
            },
            Kind::Cii,
        );
        assert!(
            cii.contains(&format!(
                r#"<ram:GlobalID schemeID="{scheme}">{id}</ram:GlobalID>"#
            )),
            "{cii}"
        );
        assert!(!cii.contains("TypeCode>58"), "{cii}");
    }
    Ok(())
}

/// A pinned sample. Missing, it is written and this returns false, so the
/// file is read before a later run treats it as the answer.
fn sample(name: &str, xml: &str) -> bool {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/samples")
        .join(name);
    match std::fs::read_to_string(&path) {
        Ok(expected) => {
            assert_eq!(xml, expected, "{name}");
            true
        }
        Err(_) => {
            std::fs::create_dir_all(path.parent().expect("samples")).expect("samples");
            std::fs::write(&path, xml).expect("sample");
            false
        }
    }
}

/// An invoice issued before the seller account was copied keeps, once, the
/// account its files printed then; after that copy no partner account and no
/// direct write moves it.
#[tokio::test]
async fn an_invoice_issued_before_the_copy_keeps_the_account_it_printed() -> Result<()> {
    let world = ready().await?;
    fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({
            "legalName": "ACME", "taxNumber": "1234567890",
            "address": "Ataturk Cad. 12", "city": "ANKARA",
        }))
        .expect("an identity"),
    )
    .await?;
    let bank = |iban: &str| xlarge_module_partners::model::NewPartnerBank {
        partner: world.customer.clone(),
        iban: iban.into(),
        holder: Some("ACME".into()),
        bic: Some("COBADEFFXXX".into()),
    };
    xlarge_module_partners::depth::add_bank(&world.handle, bank("DE89370400440532013000")).await?;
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
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let issued = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let id = issued.row.id.clone();

    // As an invoice issued before the copy: no seller account stored. The
    // guard is lifted for this one write and put back with the schema.
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT invoice_is_frozen_once_issued ON TABLE invoice;
             UPDATE type::record('invoice', $id) SET seller_account = NONE, version = version + 1;",
        )
        .bind(("id", id.clone()))
        .await
        .expect("the guard lifted")
        .check()
        .expect("the copy taken away");
    world
        .handle
        .conn()
        .query(xlarge_module_invoice::SCHEMA)
        .await
        .expect("the schema again")
        .check()
        .expect("the guard back");
    let before = invoices::get(&world.handle, &id).await?;
    assert_eq!(before.row.seller_iban, None);

    // The upgrade copies what the file printed then, once.
    assert_eq!(
        xlarge_module_invoice::payee::backfill(&world.handle).await?,
        1
    );
    let seller = fiscal::get(&world.handle).await?;
    let kept = invoices::get(&world.handle, &id).await?;
    assert_eq!(
        kept.row.seller_iban.as_deref(),
        Some("DE89370400440532013000")
    );
    assert_eq!(kept.row.seller_bic.as_deref(), Some("COBADEFFXXX"));
    let ubl = files::written(&world.handle, &kept, &seller, Kind::Peppol).await?;
    assert!(
        ubl.contains("<cbc:ID>DE89370400440532013000</cbc:ID>"),
        "{ubl}"
    );

    // A partner account that sorts first, typed after the upgrade, changes
    // nothing, and the copy is not written twice.
    xlarge_module_partners::depth::add_bank(&world.handle, bank("AL47212110090000000235698741"))
        .await?;
    assert_eq!(
        xlarge_module_invoice::payee::backfill(&world.handle).await?,
        0
    );
    let ubl = files::written(&world.handle, &kept, &seller, Kind::Peppol).await?;
    assert!(
        ubl.contains("<cbc:ID>DE89370400440532013000</cbc:ID>"),
        "{ubl}"
    );
    assert!(!ubl.contains("AL47212110090000000235698741"), "{ubl}");

    // The database keeps the copy: a direct write is refused.
    let refused = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('invoice', $id)
             SET seller_account = { iban: 'AL47212110090000000235698741' }, version = version + 1;",
        )
        .bind(("id", id.clone()))
        .await
        .expect("a reply")
        .check();
    let refused = format!("{:?}", refused.expect_err("the copy moved"));
    assert!(refused.contains("invoice.frozen"), "{refused}");
    let still = invoices::get(&world.handle, &id).await?;
    assert_eq!(
        still.row.seller_iban.as_deref(),
        Some("DE89370400440532013000")
    );
    Ok(())
}

/// Every amount written in `tag`, in the order of the file.
fn amounts(xml: &str, tag: &str) -> Vec<Decimal> {
    xml.split(&format!("<{tag}"))
        .skip(1)
        .filter(|rest| rest.starts_with([' ', '>']))
        .map(|rest| {
            let (_, rest) = rest.split_once('>').expect("the tag ends");
            d(rest.split_once('<').expect("the amount ends").0)
        })
        .collect()
}

fn one(xml: &str, tag: &str) -> Decimal {
    let found = amounts(xml, tag);
    assert_eq!(found.len(), 1, "{tag}: {xml}");
    found[0]
}

/// The sums EN 16931 asks of a file, over what the file itself says.
/// `header` is the document, `lines` its lines' net amounts.
struct Said {
    lines: Vec<Decimal>,
    net: Decimal,
    base: Decimal,
    bases: Vec<Decimal>,
    rates: Vec<Decimal>,
    vats: Vec<Decimal>,
    vat: Decimal,
    gross: Decimal,
    rounding: Decimal,
    payable: Decimal,
}

impl Said {
    fn ubl(xml: &str) -> Self {
        let (header, lines) = xml.split_once("<cac:InvoiceLine>").expect("a line");
        let mut vats = amounts(header, "cbc:TaxAmount");
        let vat = vats.remove(0);
        Self {
            lines: amounts(lines, "cbc:LineExtensionAmount"),
            net: one(header, "cbc:LineExtensionAmount"),
            base: one(header, "cbc:TaxExclusiveAmount"),
            bases: amounts(header, "cbc:TaxableAmount"),
            rates: amounts(header, "cbc:Percent"),
            vats,
            vat,
            gross: one(header, "cbc:TaxInclusiveAmount"),
            rounding: amounts(header, "cbc:PayableRoundingAmount")
                .into_iter()
                .sum(),
            payable: one(header, "cbc:PayableAmount"),
        }
    }

    fn cii(xml: &str) -> Self {
        let (lines, header) = xml
            .split_once("<ram:ApplicableHeaderTradeSettlement>")
            .expect("the settlement");
        Self {
            lines: amounts(lines, "ram:LineTotalAmount"),
            net: one(header, "ram:LineTotalAmount"),
            base: one(header, "ram:TaxBasisTotalAmount"),
            bases: amounts(header, "ram:BasisAmount"),
            rates: amounts(header, "ram:RateApplicablePercent"),
            vats: amounts(header, "ram:CalculatedAmount"),
            vat: one(header, "ram:TaxTotalAmount"),
            gross: one(header, "ram:GrandTotalAmount"),
            rounding: amounts(header, "ram:RoundingAmount").into_iter().sum(),
            payable: one(header, "ram:DuePayableAmount"),
        }
    }

    fn agrees(&self, xml: &str) {
        let sum = |all: &[Decimal]| all.iter().copied().sum::<Decimal>();
        assert_eq!(sum(&self.lines), self.net, "BR-CO-10: {xml}");
        assert_eq!(self.net, self.base, "BR-CO-13: {xml}");
        assert_eq!(sum(&self.bases), self.base, "the bases: {xml}");
        assert_eq!(sum(&self.vats), self.vat, "BR-CO-14: {xml}");
        assert_eq!(self.base + self.vat, self.gross, "BR-CO-15: {xml}");
        assert_eq!(self.gross + self.rounding, self.payable, "BR-CO-16: {xml}");
        for ((base, rate), vat) in self.bases.iter().zip(&self.rates).zip(&self.vats) {
            let worked = (base * rate / d("100"))
                .round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero);
            assert_eq!(*vat, worked, "BR-CO-17: {xml}");
        }
    }
}

/// A dinar has three places and the format two. Three lines of 1.004 and one
/// of 2.345 come to 5.357, and each rounded apart comes to 5.35: the file
/// adds up at two places, and its rounding amount leaves what is owed right.
/// Lira, and yen, carry none. VAT withheld on a dinar invoice has no term in
/// the format, so that file is refused.
#[tokio::test]
async fn a_dinar_invoice_s_file_adds_up_at_two_places() -> Result<()> {
    let world = ready().await?;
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
    for (price, code) in [
        ("1", "KDV20"),
        ("1", "KDV20"),
        ("1", "KDV20"),
        ("2", "KDV10"),
    ] {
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
                vat_code: code.into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    let lira = invoices::get(&world.handle, &draft.row.id).await?;
    let seller = fiscal::get(&world.handle).await?;
    // The same invoice as the module works it out in a currency of
    // `places`: each line rounded there, the totals the sums of the lines.
    let priced = |currency: &str, places: u32, prices: [&str; 4]| {
        let mut told = lira.clone();
        told.row.currency = currency.into();
        told.row.places = i64::from(places);
        for (line, price) in told.lines.iter_mut().zip(prices) {
            line.row.unit_price = d(price);
            line.net = d(price);
            line.vat = (line.net * line.row.vat_rate / d("100")).round_dp_with_strategy(
                places,
                rust_decimal::RoundingStrategy::MidpointAwayFromZero,
            );
            line.gross = line.net + line.vat;
        }
        for share in &mut told.vat_by_rate {
            let of = |figure: fn(&xlarge_module_invoice::model::Line) -> Decimal| {
                told.lines
                    .iter()
                    .filter(|line| line.row.vat_code == share.code)
                    .map(figure)
                    .sum::<Decimal>()
            };
            (share.base, share.vat) = (of(|line| line.net), of(|line| line.vat));
        }
        told.net = told.lines.iter().map(|line| line.net).sum();
        told.vat = told.lines.iter().map(|line| line.vat).sum();
        told.gross = told.net + told.vat;
        told
    };
    let dinars = priced("KWD", 3, ["1.004", "1.004", "1.004", "2.345"]);
    assert_eq!(dinars.gross, d("6.195"));
    for (kind, said) in [
        (Kind::Peppol, Said::ubl as fn(&str) -> Said),
        (Kind::XrechnungUbl, Said::ubl),
        (Kind::Cii, Said::cii),
        (Kind::XrechnungCii, Said::cii),
        (Kind::FacturX, Said::cii),
    ] {
        let xml = files::written(&world.handle, &dinars, &seller, kind).await?;
        let found = said(&xml);
        found.agrees(&xml);
        assert_eq!(found.payable, d("6.20"), "what is owed: {xml}");
        assert_eq!(found.rounding, d("0.01"), "{xml}");
        assert!(xml.contains(">1.004<"), "the price keeps its place: {xml}");
        for (currency, places, prices) in [
            ("TRY", 2, ["1.01", "1.01", "1.01", "2.35"]),
            ("JPY", 0, ["10", "10", "10", "20"]),
        ] {
            let xml = files::written(
                &world.handle,
                &priced(currency, places, prices),
                &seller,
                kind,
            )
            .await?;
            assert!(!xml.contains("RoundingAmount"), "{currency}: {xml}");
        }

        let mut withheld = dinars.clone();
        withheld.withheld = d("0.300");
        let why = files::written(&world.handle, &withheld, &seller, kind)
            .await
            .expect_err("no term holds it");
        assert_eq!(why.code, "invoice.file_cannot_agree");
    }
    Ok(())
}

/// An issued invoice of these lines, each a quantity, a price, a discount in
/// per cent and a VAT, where prices have the tax in them or not.
async fn sold(
    world: &super::rules::World,
    inside: bool,
    lines: &[[&str; 4]],
    loyalty: i64,
) -> Result<Invoice> {
    tax_engine::set_policy(
        &world.ctx,
        tax_engine::PolicyChange {
            price_included: inside,
            rounding: "line".into(),
        },
    )
    .await?;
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
    for [qty, price, discount, code] in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d(qty),
                unit: None,
                unit_price: d(price),
                discount: Some(d(discount)),
                vat_code: (*code).into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    if loyalty > 0 {
        world
            .handle
            .conn()
            .query(
                "UPDATE invoice_line SET loyalty_discount = $loyalty
                     WHERE invoice = type::record('invoice', $id) AND position = 1;",
            )
            .bind(("id", draft.row.id.clone()))
            .bind(("loyalty", loyalty))
            .await?
            .check()?;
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

/// The prices of a file's lines as they are written, and its lines' amounts.
fn prices(kind: Kind, xml: &str) -> (Vec<String>, Vec<Decimal>) {
    let (lines, price, net) = if matches!(kind, Kind::Peppol | Kind::XrechnungUbl) {
        let (_, lines) = xml.split_once("<cac:InvoiceLine>").expect("a line");
        (lines, "<cbc:PriceAmount", "cbc:LineExtensionAmount")
    } else {
        let (lines, _) = xml
            .split_once("<ram:ApplicableHeaderTradeAgreement>")
            .expect("the agreement");
        (lines, "<ram:ChargeAmount", "ram:LineTotalAmount")
    };
    let prices = lines
        .split(price)
        .skip(1)
        .map(|rest| {
            let (_, rest) = rest.split_once('>').expect("the tag ends");
            rest.split_once('<').expect("the price ends").0.to_string()
        })
        .collect();
    (prices, amounts(lines, net))
}

const KINDS: [Kind; 5] = [
    Kind::Peppol,
    Kind::XrechnungUbl,
    Kind::Cii,
    Kind::XrechnungCii,
    Kind::FacturX,
];

/// EN 16931's BT-146 is "the price of an item, exclusive of VAT, after
/// subtracting item price discount", and a line's amount is the quantity times
/// that price. So it is in each file, with the tax in the typed prices too.
#[tokio::test]
async fn a_line_s_price_is_before_tax_and_comes_to_its_amount() -> Result<()> {
    let world = ready().await?;
    let seller = fiscal::get(&world.handle).await?;
    let lines = [
        ["10", "12", "0", "KDV20"],
        ["3", "10", "0", "KDV20"],
        ["10", "12", "10", "KDV20"],
        ["3", "10.99", "7.5", "KDV20"],
        ["1000", "0.0375", "0", "KDV20"],
        ["2.5", "1234.56", "12.25", "KDV10"],
        ["7", "9.99", "100", "KDV20"],
    ];
    let inside = sold(&world, true, &lines, 0).await?;
    // The workspace's choice of today is not asked of an issued invoice.
    let outside = sold(&world, false, &lines[2..4], 0).await?;
    // 1.37 off what is paid is 1.14 off the net.
    let loyal = sold(&world, false, &[["3", "10", "0", "KDV20"]], 137).await?;
    for kind in KINDS {
        for (invoice, said) in [
            (
                &inside,
                &[
                    "10.00", "8.333", "9.00", "8.473", "0.03125", "984.844", "0.00",
                ][..],
            ),
            (&outside, &["10.80", "10.167"][..]),
            (&loyal, &["9.62"][..]),
        ] {
            let xml = files::written(&world.handle, invoice, &seller, kind).await?;
            let (prices, nets) = prices(kind, &xml);
            assert_eq!(prices, said, "{xml}");
            for ((price, net), line) in prices.iter().zip(&nets).zip(&invoice.lines) {
                let worth = (line.row.qty * d(price)).round_dp_with_strategy(
                    2,
                    rust_decimal::RoundingStrategy::MidpointAwayFromZero,
                );
                assert_eq!((worth, *net), (line.net, line.net), "{price}: {xml}");
            }
            // The discount is in the price, and is not said a second time.
            assert!(!xml.contains("Allowance"), "{xml}");
        }
    }
    Ok(())
}

/// An invoice issued under the rules before keeps the file it had, and one
/// whose prices have no tax in them and no discount is the same bytes as ever.
#[tokio::test]
async fn a_european_file_issued_before_keeps_its_price() -> Result<()> {
    let world = ready().await?;
    let seller = fiscal::get(&world.handle).await?;
    let taxed = sold(&world, true, &[["10", "12", "0", "KDV20"]], 0).await?;
    let less = sold(&world, false, &[["3", "10.99", "7.5", "KDV20"]], 0).await?;
    // At two places the price comes to the amount, so it needs no more.
    let plain = [["10", "0.33", "0", "KDV20"], ["1", "10.1267", "0", "KDV20"]];
    let plain = sold(&world, false, &plain, 0).await?;
    let small = [
        ["1000", "0.0375", "0", "KDV20"],
        ["7", "0.333", "0", "KDV20"],
    ];
    let small = sold(&world, false, &small, 0).await?;
    for kind in KINDS {
        for (invoice, had, same) in [
            (&taxed, &["12.00"][..], false),
            (&less, &["10.17"][..], false),
            (&plain, &["0.33", "10.13"][..], true),
            (&small, &["0.04", "0.33"][..], false),
        ] {
            let now = files::written(&world.handle, invoice, &seller, kind).await?;
            for rules in [None, Some("2026-12")] {
                let mut older = invoice.clone();
                older.row.file_rules = rules.map(str::to_string);
                let kept = files::written(&world.handle, &older, &seller, kind).await?;
                assert_eq!(prices(kind, &kept).0, had, "{rules:?}: {kept}");
                assert_eq!(kept == now, same, "{rules:?}: {now}");
            }
        }
    }
    Ok(())
}

/// A price typed without tax and with no discount takes the places its amount
/// needs too: a small part is sold by the thousand.
#[tokio::test]
async fn a_small_price_typed_without_tax_comes_to_its_amount() -> Result<()> {
    let world = ready().await?;
    let seller = fiscal::get(&world.handle).await?;
    let lines = [
        ["1000", "0.0375", "0", "KDV20"],
        ["10", "10.125", "0", "KDV20"],
        ["3", "10.125", "0", "KDV20"],
        ["1", "10.1267", "0", "KDV20"],
        ["10", "10", "0", "KDV20"],
        ["0.37", "9.99", "0", "KDV20"],
    ];
    let invoice = sold(&world, false, &lines, 0).await?;
    for kind in KINDS {
        let xml = files::written(&world.handle, &invoice, &seller, kind).await?;
        let (prices, nets) = prices(kind, &xml);
        assert_eq!(
            prices,
            ["0.0375", "10.125", "10.125", "10.13", "10.00", "9.99"],
            "{xml}"
        );
        for ((price, net), line) in prices.iter().zip(&nets).zip(&invoice.lines) {
            let worth = (line.row.qty * d(price))
                .round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero);
            assert_eq!((worth, *net), (line.net, line.net), "{price}: {xml}");
        }
    }
    Ok(())
}

/// The last line may take what rounding on the whole invoice left over. Within
/// the two cents the norm allows its price is the typed one; beyond them it is
/// the one its amount gives.
#[tokio::test]
async fn a_line_that_took_the_rounding_keeps_the_norm_s_two_cents() -> Result<()> {
    let world = ready().await?;
    let seller = fiscal::get(&world.handle).await?;
    let sold = sold(&world, false, &[["10", "10", "0", "KDV20"]], 0).await?;
    for (net, price) in [
        ("100.02", "10.00"),
        ("100.03", "10.003"),
        ("99.95", "9.995"),
    ] {
        let mut invoice = sold.clone();
        invoice.lines[0].net = d(net);
        invoice.net = d(net);
        for kind in KINDS {
            let xml = files::written(&world.handle, &invoice, &seller, kind).await?;
            assert_eq!(prices(kind, &xml).0, [price], "{net}: {xml}");
        }
    }
    Ok(())
}

/// A dinar's line is carried at two places, and its price comes to that.
#[tokio::test]
async fn a_dinar_s_price_before_tax_comes_to_what_the_file_says() -> Result<()> {
    let world = ready().await?;
    let seller = fiscal::get(&world.handle).await?;
    let mut dinars = sold(&world, true, &[["7", "1.005", "0", "KDV20"]], 0).await?;
    dinars.row.currency = "KWD".into();
    dinars.row.places = 3;
    let line = &mut dinars.lines[0];
    (line.net, line.vat, line.gross) = (d("5.863"), d("1.172"), d("7.035"));
    (dinars.net, dinars.vat, dinars.gross) = (d("5.863"), d("1.172"), d("7.035"));
    for kind in KINDS {
        let xml = files::written(&world.handle, &dinars, &seller, kind).await?;
        let (prices, nets) = prices(kind, &xml);
        assert_eq!(
            (prices[0].as_str(), nets[0]),
            ("0.8375", d("5.86")),
            "{xml}"
        );
    }
    Ok(())
}
