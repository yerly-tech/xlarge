//! The file `invoice` writes is the file this module checks (spec 184).

use rust_decimal::Decimal;
use xlarge_module_edocument::check::{self, check};
use xlarge_module_invoice::model::{Identity, Invoice, InvoiceRow, Line, LineRow, VatShare};
use xlarge_module_invoice::ubl;

fn dec(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

pub(super) fn paper(
    profile: &str,
    kind: &str,
    registered: bool,
    withhold: bool,
) -> (Invoice, Identity) {
    let withheld = if withhold { dec("0.8") } else { Decimal::ZERO };
    let export = profile == "export";
    let vat = if export { Decimal::ZERO } else { dec("2") };
    let gross = dec("10") + vat;
    let back = kind == "return";
    let line = Line {
        row: LineRow {
            id: "line".into(),
            position: 1,
            product: None,
            description: "Paper".into(),
            qty: dec("1"),
            unit: Some("C62".into()),
            unit_price: dec("10"),
            discount: Decimal::ZERO,
            vat_code: "KDV20A".into(),
            vat_rate: if export { Decimal::ZERO } else { dec("20") },
            exemption_code: export.then(|| "301".into()),
            exemption_reason: export.then(|| "Export of goods".into()),
            customs_code: export.then(|| "382200000000".into()),
            withholding_code: withhold.then(|| "601".into()),
            withholding_fraction: withhold.then(|| dec("0.4")),
            declaration_tag: None,
            vat_formula: None,
            line_kind: "product".into(),
            signed_gross: None,
            down_payment: None,
            loyalty_discount: 0,
        },
        currency: "TRY".into(),
        net: dec("10"),
        vat,
        withheld,
        gross,
    };
    let invoice = Invoice {
        row: InvoiceRow {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            number: Some("EAR2026000000001".into()),
            profile: Some(profile.into()),
            registered_export: registered,
            state: "issued".into(),
            brought: false,
            partner: "buyer".into(),
            sales_order: None,
            sales_order_code: None,
            currency: "TRY".into(),
            base_currency: "TRY".into(),
            places: 2,
            salesperson: None,
            rate: None,
            rate_kind: None,
            rate_day: None,
            written_on: "2026-01-15".into(),
            issued_on: Some("2026-01-15".into()),
            payment_days: 30,
            due_on: "2026-02-14".into(),
            payment_term: None,
            payment_term_name: None,
            payment_discount_percent: None,
            payment_discount_days: None,
            note: None,
            rounding: Decimal::ZERO,
            rounding_account: None,
            incoterm: export.then(|| "CIF".into()),
            transport_mode: export.then(|| "3".into()),
            sold_abroad: None,
            file_rules: Some("2026-12".into()),
            auto_post: "no".into(),
            post_refused: None,
            post_refused_params: None,
            post_on: None,
            customer_name: "Buyer".into(),
            customer_tax_number: Some("1111111111".into()),
            customer_tax_office: None,
            customer_address: None,
            customer_city: Some("Izmir".into()),
            customer_district: Some("Konak".into()),
            customer_first_name: None,
            customer_family_name: None,
            customer_country: if export { "DE" } else { "TR" }.into(),
            customer_e_invoice: true,
            cancelled_on: None,
            kind: kind.into(),
            refers_to_number: back.then(|| "SUP2026000000001".into()),
            refers_to_date: back.then(|| "2026-01-10".into()),
            seller_iban: Some("TR330006100519786457841326".into()),
            seller_bic: None,
            version: 1,
        },
        lines: vec![line],
        net: dec("10"),
        vat,
        withheld,
        gross,
        vat_by_rate: vec![VatShare {
            code: "KDV20A".into(),
            rate: if export { Decimal::ZERO } else { dec("20") },
            base: dec("10"),
            vat,
        }],
        draft: false,
        editable: false,
        correctable: false,
        issued: true,
        paid: Decimal::ZERO,
        returned: Decimal::ZERO,
        open: gross - withheld,
        credit: Decimal::ZERO,
        payment_state: "open".into(),
        payable: true,
        payments: vec![],
        returns: vec![],
        terms: None,
        intercompany_warning: None,
    };
    let seller = Identity {
        legal_name: Some("North Mill".into()),
        tax_number: Some("1234567890".into()),
        tax_office: Some("Kadikoy".into()),
        address: Some("Street".into()),
        city: Some("Istanbul".into()),
        district: Some("Kadikoy".into()),
        first_name: None,
        family_name: None,
        efatura_letters: "EFA".into(),
        earsiv_letters: "EAR".into(),
        export_letters: "IHR".into(),
        eirsaliye_letters: "EIR".into(),
        e_despatch: false,
        version: 1,
    };
    (invoice, seller)
}

#[test]
fn the_invoice_file_checks_for_every_profile_and_type_it_writes() {
    let cases = [
        ("efatura", "sale", false, false, "TEMELFATURA", "SATIS"),
        ("ticari", "sale", false, false, "TICARIFATURA", "SATIS"),
        ("kamu", "sale", false, false, "KAMU", "SATIS"),
        ("export", "sale", false, false, "IHRACAT", "ISTISNA"),
        ("earsiv", "sale", false, false, "EARSIVFATURA", "SATIS"),
        (
            "earsiv",
            "sale",
            true,
            false,
            "EARSIVFATURA",
            "IHRACKAYITLI",
        ),
        ("efatura", "sale", false, true, "TEMELFATURA", "TEVKIFAT"),
        ("efatura", "return", false, false, "TEMELFATURA", "IADE"),
        (
            "efatura",
            "return",
            false,
            true,
            "TEMELFATURA",
            "TEVKIFATIADE",
        ),
    ];
    for (profile, kind, registered, withhold, profile_id, type_code) in cases {
        let (invoice, seller) = paper(profile, kind, registered, withhold);
        let first = ubl::document(&invoice, &seller);
        let second = ubl::document(&invoice, &seller);
        assert_eq!(first, second, "{profile_id} written twice is the same file");
        let checked = check(&first).unwrap_or_else(|err| panic!("{profile_id}: {err:?}"));
        assert_eq!(checked.customization, "TR1.2");
        assert_eq!(checked.profile, profile_id);
        assert_eq!(checked.type_code, type_code);
        assert_eq!(checked.number, "EAR2026000000001");
        // The package dated 2026-12-23 writes TR1.2.1; both are taken.
        let newer = check(&first.replace(">TR1.2<", ">TR1.2.1<")).expect("TR1.2.1");
        assert_eq!(newer.customization, "TR1.2.1");
    }

    let (invoice, seller) = paper("efatura", "sale", false, false);
    let xml = ubl::document(&invoice, &seller);
    let incoming =
        check::read_incoming(&xml, chrono::NaiveDate::from_ymd_opt(2026, 11, 12).unwrap())
            .expect("the file invoice writes is readable");
    assert_eq!(incoming.supplier_name, "North Mill");
    assert_eq!(incoming.net_kurus, 1000);
    assert_eq!(incoming.vat_kurus, 200);
    assert_eq!(incoming.lines.len(), 1);

    let err = check(&xml.replace("TEMELFATURA", "YOK")).expect_err("profile");
    assert_eq!(err.code, "edocument.bad_profile");
    let err = check(&xml.replace("SATIS", "OZELMATRAH")).expect_err("type");
    assert_eq!(err.code, "edocument.bad_type");
    let err = check(&xml.replace("TR1.2", "TR9.9")).expect_err("customization");
    assert_eq!(err.code, "edocument.bad_file");
}
