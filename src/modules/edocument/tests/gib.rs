//! The files this product writes, held to what GIB accepts.
//!
//! Every file here is issued by the product: a sale to a company and to a
//! person, a withheld sale, a return to a supplier, a credit note, a sale
//! without VAT, one with code 555, one to a public body, a sale in euros, an
//! export and a despatch advice. Each keeps the business rules
//! (`edocument::rules`), and each is left in `target/gib` for `just gib-xsd`,
//! which holds it to the package's own XSD. The signature and `UBLExtensions`
//! are the integrator's to add, so the files left there carry a placeholder
//! for the two.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_edocument::check;
use xlarge_module_edocument::despatch::{self, Ask};
use xlarge_module_edocument::rules::{self, Rule, broken, said};
use xlarge_module_invoice::model::{
    IdentityChange, Invoice, Issuing, NewInvoice, NewLine, PartnerFiscalChange,
};
use xlarge_module_invoice::notes::{self, NewNote, NewNoteLine};
use xlarge_module_invoice::{fiscal, identity, invoices, published, rounding, ubl};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_module_stock::delivery;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self as people, NewUser, Role};
use xlarge_platform::tenant;

/// The company's one account, as the bank module would answer.
struct Account;

impl published::SellerAccount for Account {
    fn module(&self) -> &'static str {
        "invoice"
    }

    fn seller_iban<'a>(
        &'a self,
        _handle: &'a Handle,
        _company: &'a str,
        _currency: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(async { Ok(Some("TR330006100519786457841326".to_string())) })
    }
}

pub(super) struct World {
    pub(super) handle: Handle,
    pub(super) ctx: Ctx,
}

pub(super) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

pub(super) async fn ready() -> Result<World> {
    Ok(ready_with_db().await?.1)
}

pub(super) async fn ready_with_db() -> Result<(Db, World)> {
    xlarge_module_invoice::payee::wire(&Account);
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-02T09:00:00Z").expect("an instant"));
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
    people::migrate(&handle).await?;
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
    xlarge_module_invoice::seed(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_edocument::migrate(&handle).await?;
    for module in ["partners", "sales", "invoice", "stock", "edocument"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let keeper = people::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = people::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    for (sku, name, customs, kind) in [
        ("BUFFER", "pH 7 buffer", Some("382200000000"), None),
        ("PLAIN", "Unnumbered goods", None, None),
        ("ADVICE", "Method advice", None, Some("service")),
    ] {
        xlarge_module_products::actions::create(
            &handle,
            xlarge_module_products::model::NewRecord {
                sku: sku.into(),
                name: name.into(),
                barcode: None,
                customs_code: customs.map(str::to_string),
                unit: "KG".into(),
                kind: kind.map(str::to_string),
            },
        )
        .await?;
    }
    xlarge_module_stock::actions::move_stock(
        &handle,
        &keeper.id,
        "receipt",
        xlarge_module_stock::model::Moving {
            sku: "BUFFER".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("50"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-08-01",
    )
    .await?;
    Ok((db, World { handle, ctx }))
}

async fn seller(world: &World, change: serde_json::Value) -> Result<()> {
    identity::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(change).expect("an identity"),
    )
    .await
    .map(|_| ())
}

/// The seller with everything the file names.
pub(super) async fn whole_seller(world: &World) -> Result<()> {
    seller(
        world,
        json!({
            "legalName": "Acme Lab & Co.", "taxNumber": "1234567890",
            "taxOffice": "Kozyatagi", "address": "Ataturk Cad. 12",
            "city": "Istanbul", "district": "Kadikoy",
        }),
    )
    .await
}

pub(super) async fn partner(world: &World, card: serde_json::Value) -> Result<String> {
    Ok(xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(card).expect("a partner"),
    )
    .await?
    .id)
}

pub(super) async fn receives(
    world: &World,
    partner: &str,
    profile: Option<&str>,
    position: Option<&str>,
    country: Option<&str>,
) -> Result<()> {
    let found = identity::partner_fiscal(&world.handle, partner).await?;
    identity::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: partner.into(),
            version: found.version,
            e_invoice: Some(profile.is_some()),
            e_despatch: None,
            e_profile: profile.map(str::to_string),
            tax_office: Some(Some("Konak".into())),
            country: country.map(str::to_string),
            fiscal_position: position.map(|id| Some(id.to_string())),
        },
    )
    .await
    .map(|_| ())
}

pub(super) async fn company(world: &World, name: &str, tax: &str) -> Result<String> {
    partner(
        world,
        json!({
            "name": name, "kind": "both", "taxNumber": tax,
            "address": "Kordon 1", "city": "Izmir", "district": "Konak", "zip": "35250",
        }),
    )
    .await
}

/// A customer with a name and nothing else.
pub(super) async fn bare(world: &World, name: &str) -> Result<String> {
    partner(world, json!({ "name": name, "kind": "customer" })).await
}

pub(super) async fn draft(
    world: &World,
    partner: &str,
    currency: Option<&str>,
    lines: &[(Option<&str>, &str, Option<&str>)],
) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: partner.into(),
            currency: currency.map(str::to_string),
            payment_days: Some(30),
            note: Some("Thank you".into()),
        },
    )
    .await?;
    for (product, vat, withholding) in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: product.map(str::to_string),
                description: Some("Sampling & analysis".into()),
                qty: d("2"),
                unit: None,
                unit_price: d("50.25"),
                discount: None,
                vat_code: (*vat).into(),
                withholding_code: withholding.map(str::to_string),
            },
        )
        .await?;
    }
    invoices::get(&world.handle, &draft.row.id).await
}

pub(super) async fn issue(world: &World, draft: &Invoice, rate: Option<&str>) -> Result<Invoice> {
    let now = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: now.row.id,
            version: now.row.version,
            rate: rate.map(d),
        },
    )
    .await
}

pub(super) async fn file(world: &World, invoice: &Invoice) -> Result<String> {
    let seller = identity::get(&world.handle).await?;
    ubl::file(&world.handle, invoice, &seller).await
}

/// The draft marked as a sale recorded for a later export.
pub(super) async fn for_export(world: &World, draft: &Invoice) -> Result<Invoice> {
    invoices::update(
        &world.ctx,
        serde_json::from_value(json!({
            "id": draft.row.id, "version": draft.row.version, "registeredExport": true,
        }))
        .expect("a change"),
    )
    .await
}

/// A fiscal position that sends 20% to `to` and keeps `code` with it.
pub(super) async fn position(world: &World, name: &str, to: &str, code: &str) -> Result<String> {
    let made = fiscal::save(
        &world.handle,
        serde_json::from_value(json!({ "name": name, "exemptionCode": code })).expect("one"),
    )
    .await?;
    fiscal::map_tax(
        &world.handle,
        serde_json::from_value(json!({
            "position": made.id, "fromCode": "KDV20", "toCode": to, "exemptionCode": code,
        }))
        .expect("a map"),
    )
    .await?;
    Ok(made.id)
}

/// An order shipped for this customer, and its delivery note's id.
pub(super) async fn shipped(world: &World, customer: &str) -> Result<String> {
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: customer.into(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        serde_json::from_value(json!({
            "id": order.row.id, "product": "BUFFER", "qty": "2", "unitPrice": "10",
            "vatCode": "KDV20",
        }))
        .expect("a line"),
    )
    .await?;
    let now = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &world.ctx,
        serde_json::from_value(json!({ "id": now.row.id, "version": now.row.version }))
            .expect("at"),
    )
    .await?;
    delivery::reserve_order(&world.handle, &order.row.id, "2026-10-02").await?;
    Ok(delivery::ship_order(&world.ctx, &order.row.id).await?.id)
}

pub(super) fn driven(id: &str) -> Ask {
    Ask {
        id: id.into(),
        plate: Some("34 ABC 34".into()),
        driver_first_name: Some("Mehmet".into()),
        driver_family_name: Some("Demir".into()),
        driver_number: Some("10000000146".into()),
        ..Ask::default()
    }
}

/// Every file, by name, each written by the product.
async fn files(world: &World) -> Result<Vec<(&'static str, String)>> {
    whole_seller(world).await?;
    let mut out = Vec::new();

    let buyer = company(world, "Deniz Su A.S.", "1111111114").await?;
    receives(world, &buyer, Some("ticari"), None, None).await?;
    let sale = draft(
        world,
        &buyer,
        None,
        &[(None, "KDV20", None), (None, "KDV10", None)],
    )
    .await?;
    let sale = issue(world, &sale, None).await?;
    out.push(("sale_company", file(world, &sale).await?));

    let person = partner(
        world,
        json!({
            "name": "Ada Kaya", "firstName": "Ada", "familyName": "Kaya",
            "kind": "customer", "taxNumber": "10000000146",
            "address": "Kordon 2", "city": "Izmir", "district": "Konak",
        }),
    )
    .await?;
    receives(world, &person, Some("temel"), None, None).await?;
    let sale_person = draft(world, &person, None, &[(None, "KDV20", None)]).await?;
    let sale_person = issue(world, &sale_person, None).await?;
    out.push(("sale_person", file(world, &sale_person).await?));

    // An e-Archive customer with nothing but a name and a number is still
    // issued, and the file is one the schema takes.
    let paper = partner(
        world,
        json!({ "name": "Kuzey Ltd", "kind": "customer", "taxNumber": "2222222224" }),
    )
    .await?;
    let archive = draft(world, &paper, None, &[(None, "KDV20", None)]).await?;
    let archive = issue(world, &archive, None).await?;
    assert_eq!(archive.row.profile.as_deref(), Some("earsiv"));
    out.push(("sale_archive", file(world, &archive).await?));

    world
        .handle
        .conn()
        .query("CREATE invoice_withholding SET code = '601', name = 'works', fraction = 0.4dec;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let withheld = draft(
        world,
        &buyer,
        None,
        &[(None, "KDV20", Some("601")), (None, "KDV20", None)],
    )
    .await?;
    let withheld = issue(world, &withheld, None).await?;
    out.push(("withheld", file(world, &withheld).await?));
    // A price note on it withholds the same part of its own VAT, either way.
    let own = identity::get(&world.handle).await?;
    for name in ["withheld_credit", "withheld_debit"] {
        let asked = NewNote {
            invoice: withheld.row.id.clone(),
            id: None,
            lines: (1..=2)
                .map(|position| NewNoteLine {
                    position,
                    net: d("10"),
                })
                .collect(),
            note: None,
            day: None,
            credit_note: None,
        };
        let note = if name == "withheld_credit" {
            notes::credit_note(&world.ctx, asked).await?
        } else {
            notes::debit_note(&world.ctx, asked).await?
        };
        out.push((name, ubl::note_document(&note, &withheld, &own)));
    }

    let back = sent_back(world, &buyer, "SUP2026000000001").await?;
    let back = issue(world, &back, None).await?;
    out.push(("return", file(world, &back).await?));
    // A withheld return has no screen of its own yet: the same issued return,
    // its line withheld.
    let mut held_back = back.clone();
    held_back.lines[0].row.withholding_code = Some("601".into());
    held_back.lines[0].row.withholding_fraction = Some(d("0.4"));
    held_back.lines[0].withheld = d("1.60");
    held_back.withheld = d("1.60");
    out.push(("withheld_return", file(world, &held_back).await?));

    let note = notes::credit_note(
        &world.ctx,
        NewNote {
            invoice: sale.row.id.clone(),
            id: None,
            lines: vec![NewNoteLine {
                position: 1,
                net: d("10"),
            }],
            note: Some("price difference".into()),
            day: None,
            credit_note: None,
        },
    )
    .await?;
    let identity = identity::get(&world.handle).await?;
    out.push(("credit_note", ubl::note_document(&note, &sale, &identity)));

    let exempt = company(world, "Diplomat", "3333333339").await?;
    let free = position(world, "Diplomatic", "KDV0", "302").await?;
    receives(world, &exempt, Some("temel"), Some(&free), None).await?;
    let zero = draft(world, &exempt, None, &[(None, "KDV20", None)]).await?;
    let zero = issue(world, &zero, None).await?;
    out.push(("zero_rated", file(world, &zero).await?));

    let asset = company(world, "Used Goods", "4444444444").await?;
    let kept_rate = position(world, "Fixed assets", "KDV20", "555").await?;
    receives(world, &asset, Some("temel"), Some(&kept_rate), None).await?;
    let fixed = draft(world, &asset, None, &[(None, "KDV20", None)]).await?;
    let fixed = issue(world, &fixed, None).await?;
    out.push(("code_555", file(world, &fixed).await?));

    let exporter = company(world, "Exporter", "6666666667").await?;
    let registered = position(world, "Registered", "KDV0", "701").await?;
    receives(world, &exporter, Some("temel"), Some(&registered), None).await?;
    let later = draft(world, &exporter, None, &[(Some("BUFFER"), "KDV20", None)]).await?;
    let later = for_export(world, &later).await?;
    let later = issue(world, &later, None).await?;
    out.push(("registered_export", file(world, &later).await?));

    let public = company(world, "Public Body", "5555555553").await?;
    receives(world, &public, Some("kamu"), None, None).await?;
    let kamu = draft(world, &public, None, &[(None, "KDV20", None)]).await?;
    let kamu = issue(world, &kamu, None).await?;
    out.push(("public_body", file(world, &kamu).await?));

    let euros = draft(world, &buyer, Some("EUR"), &[(None, "KDV20", None)]).await?;
    let euros = issue(world, &euros, Some("47.512345")).await?;
    out.push(("foreign_currency", file(world, &euros).await?));

    let abroad = partner(
        world,
        json!({ "name": "Rhein Labor GmbH", "kind": "customer", "city": "Cologne",
                "address": "Domstrasse 1" }),
    )
    .await?;
    receives(world, &abroad, None, None, Some("DE")).await?;
    let export = draft(
        world,
        &abroad,
        Some("EUR"),
        &[(Some("BUFFER"), "KDV0", None)],
    )
    .await?;
    rounding::set_incoterm(
        &world.ctx,
        serde_json::from_value(json!({
            "id": export.row.id, "version": export.row.version,
            "incoterm": "CIF", "transportMode": "3",
        }))
        .expect("the terms"),
    )
    .await?;
    let export = issue(world, &export, Some("47.5")).await?;
    out.push(("export", file(world, &export).await?));

    let service = draft(world, &abroad, None, &[(Some("ADVICE"), "KDV0", None)]).await?;
    let service = issue(world, &service, None).await?;
    out.push(("service_abroad", file(world, &service).await?));

    let delivery = shipped(world, &buyer).await?;
    let advice = despatch::file(&world.ctx, driven(&delivery)).await?;
    out.push(("despatch_driver", advice.xml));
    let delivery = shipped(world, &buyer).await?;
    let carried = despatch::file(
        &world.ctx,
        Ask {
            id: delivery,
            time: Some("9:30".into()),
            carrier_name: Some("Hizli Kargo".into()),
            carrier_tax_number: Some("6666666667".into()),
            ..Ask::default()
        },
    )
    .await?;
    out.push(("despatch_carrier", carried.xml));
    Ok(out)
}

pub(super) async fn sent_back(world: &World, supplier: &str, number: &str) -> Result<Invoice> {
    let (id, written) = published::return_to_supplier(
        &world.ctx,
        published::ReturnToSupplier {
            partner: supplier.into(),
            currency: "TRY".into(),
            refers_to_number: number.into(),
            refers_to_date: "2026-09-15".into(),
            note: Some("Damaged goods".into()),
            lines: vec![published::ReturnLine {
                sku: "BUFFER".into(),
                description: "Returned stock".into(),
                qty: d("2"),
                unit: None,
                unit_price: d("10"),
                vat_code: "KDV20".into(),
                vat_rate: d("20"),
            }],
        },
    )
    .await?;
    world
        .handle
        .guarded(written.statement)
        .bind(written.bind, written.values)
        .bind("return_code", "TIA-1".to_string())
        .bind("xl_open", true)
        .bind("xl_companies", Vec::<String>::new())
        .run()
        .await?;
    invoices::get(&world.handle, &id).await
}

/// The two parts the integrator adds, as a placeholder: the schema asks for
/// them, and this product neither signs nor claims to.
fn with_placeholder(xml: &str) -> String {
    let root_ends = xml.find("<cbc:UBLVersionID>").expect("the head");
    let party = [
        "<cac:AccountingSupplierParty>",
        "<cac:DespatchSupplierParty>",
    ]
    .iter()
    .find_map(|tag| xml.find(tag))
    .expect("the seller");
    format!(
        r##"{}<ext:UBLExtensions xmlns:ext="urn:oasis:names:specification:ubl:schema:xsd:CommonExtensionComponents-2"><ext:UBLExtension><ext:ExtensionContent><placeholder xmlns="urn:xlarge:signature-placeholder"/></ext:ExtensionContent></ext:UBLExtension></ext:UBLExtensions>{}<cac:Signature><cbc:ID schemeID="VKN_TCKN">1234567890</cbc:ID><cac:SignatoryParty><cac:PartyIdentification><cbc:ID schemeID="VKN">1234567890</cbc:ID></cac:PartyIdentification><cac:PostalAddress><cbc:CitySubdivisionName>-</cbc:CitySubdivisionName><cbc:CityName>-</cbc:CityName><cac:Country><cbc:Name>-</cbc:Name></cac:Country></cac:PostalAddress></cac:SignatoryParty><cac:DigitalSignatureAttachment><cac:ExternalReference><cbc:URI>#placeholder</cbc:URI></cac:ExternalReference></cac:DigitalSignatureAttachment></cac:Signature>{}"##,
        &xml[..root_ends],
        &xml[root_ends..party],
        &xml[party..]
    )
}

/// Leave the files where `just gib-xsd` finds them.
pub(super) fn leave(files: &[(&'static str, String)]) {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../target/gib");
    std::fs::create_dir_all(folder).expect("target/gib");
    for (name, xml) in files {
        let root = if xml.contains("<DespatchAdvice") {
            "despatch"
        } else {
            "invoice"
        };
        std::fs::write(format!("{folder}/{root}-{name}.xml"), with_placeholder(xml))
            .expect("the file");
    }
}

fn find<'a>(files: &'a [(&'static str, String)], name: &str) -> &'a str {
    files
        .iter()
        .find(|(found, _)| *found == name)
        .map(|(_, xml)| xml.as_str())
        .expect(name)
}

/// The files keep every rule, and a file changed to break one is refused under
/// GIB's own name for that rule, with GIB's own sentence beside it.
#[tokio::test]
async fn the_files_the_product_issues_keep_the_rules_and_a_broken_one_is_named() -> Result<()> {
    let world = ready().await?;
    let files = files(&world).await?;
    leave(&files);
    for (name, xml) in &files {
        let found = broken(xml)?;
        assert!(
            found.is_empty(),
            "{name} breaks {}: {found:?}\n{xml}",
            found[0].rule.name
        );
        if xml.contains("<DespatchAdvice") {
            despatch::check(xml)?;
            despatch::check(&xml.replace(">TR1.2<", ">TR1.2.1<"))?;
        } else {
            check::check(xml)?;
            check::check(&xml.replace(">TR1.2<", ">TR1.2.1<"))?;
        }
    }

    for (name, scenario, kind) in [
        ("sale_company", "TICARIFATURA", "SATIS"),
        ("sale_person", "TEMELFATURA", "SATIS"),
        ("sale_archive", "EARSIVFATURA", "SATIS"),
        ("withheld", "TICARIFATURA", "TEVKIFAT"),
        ("return", "TEMELFATURA", "IADE"),
        ("withheld_return", "TEMELFATURA", "TEVKIFATIADE"),
        ("credit_note", "TEMELFATURA", "IADE"),
        ("withheld_credit", "TEMELFATURA", "IADE"),
        ("withheld_debit", "TICARIFATURA", "TEVKIFAT"),
        ("zero_rated", "TEMELFATURA", "ISTISNA"),
        ("code_555", "TEMELFATURA", "SATIS"),
        ("registered_export", "TEMELFATURA", "IHRACKAYITLI"),
        ("public_body", "KAMU", "SATIS"),
        ("foreign_currency", "TICARIFATURA", "SATIS"),
        ("export", "IHRACAT", "ISTISNA"),
        ("service_abroad", "EARSIVFATURA", "ISTISNA"),
    ] {
        let read = check::check(find(&files, name))?;
        assert_eq!(
            (read.profile.as_str(), read.type_code.as_str()),
            (scenario, kind),
            "{name}"
        );
    }

    let district = "<cbc:CitySubdivisionName>Konak</cbc:CitySubdivisionName>";
    let cases: Vec<(&str, &str, &str, &Rule, &str)> = vec![
        (
            "sale_company",
            ">2.1<",
            ">2.0<",
            &said::VERSION,
            "UBLVersionIDCheck",
        ),
        (
            "sale_company",
            ">TR1.2<",
            ">TR1.0<",
            &said::CUSTOMIZATION,
            "CustomizationIDCheck",
        ),
        (
            "sale_company",
            ">EFT2026",
            ">EF2026",
            &said::NUMBER,
            "InvoiceIDCheck",
        ),
        (
            "sale_company",
            ">false<",
            ">true<",
            &said::COPY,
            "CopyIndicatorCheck",
        ),
        (
            "sale_company",
            "<cbc:UUID>",
            "<cbc:UUID>x",
            &said::UUID,
            "UUIDCheck",
        ),
        (
            "return",
            ">TEMELFATURA<",
            ">TICARIFATURA<",
            &said::RETURN_SCENARIO,
            "InvoiceTypeCodeCheck",
        ),
        (
            "foreign_currency",
            "cbc:CalculationRate>",
            "cbc:Other>",
            &said::RATE,
            "CurrencyCodeCheck",
        ),
        (
            "foreign_currency",
            ">47.512345<",
            ">47.5123456<",
            &said::RATE_PLACES,
            "CurrencyCodeCheck",
        ),
        (
            "sale_company",
            r#"<cbc:PayableAmount currencyID="TRY">"#,
            r#"<cbc:PayableAmount currencyID="TRY">-"#,
            &said::AMOUNT,
            "decimalCheck",
        ),
        (
            "sale_company",
            ">1111111114<",
            ">111111111<",
            &said::VKN_LENGTH,
            "PartyIdentificationTCKNVKNCheck",
        ),
        (
            "sale_person",
            ">10000000146<",
            ">1000000014<",
            &said::TCKN_LENGTH,
            "PartyIdentificationTCKNVKNCheck",
        ),
        (
            "sale_company",
            r#"schemeID="VKN""#,
            r#"schemeID="GLN""#,
            &said::PARTY_SCHEME,
            "PartyIdentificationSchemeIDCheck",
        ),
        (
            "sale_company",
            r#"<cbc:ID schemeID="VKN">1111111114</cbc:ID>"#,
            "",
            &said::TAX_NUMBER,
            "PartyIdentificationPartyNamePersonCheck",
        ),
        (
            "sale_company",
            "<cbc:Name>Deniz Su A.S.</cbc:Name>",
            "<cbc:Name> </cbc:Name>",
            &said::PARTY_NAME,
            "PartyIdentificationPartyNamePersonCheck",
        ),
        (
            "sale_person",
            "<cbc:FamilyName>Kaya</cbc:FamilyName>",
            "",
            &said::PERSON,
            "PartyIdentificationPartyNamePersonCheck",
        ),
        (
            "withheld",
            ">TEVKIFAT<",
            ">SATIS<",
            &said::WITHHOLDING_TYPE,
            "GeneralWithholdingTaxTotalCheck",
        ),
        // Why a credit that withholds is an IADE.
        (
            "withheld_credit",
            "<cbc:InvoiceTypeCode>IADE<",
            "<cbc:InvoiceTypeCode>TEVKIFATIADE<",
            &said::WITHHOLDING_TYPE,
            "GeneralWithholdingTaxTotalCheck",
        ),
        (
            "withheld",
            ">601<",
            ">699<",
            &said::WITHHOLDING_CODE,
            "WithholdingTaxTotalCheck",
        ),
        (
            "withheld",
            "<cbc:Percent>40<",
            "<cbc:Percent>50<",
            &said::WITHHOLDING_PERCENT,
            "WithholdingTaxTotalCheck",
        ),
        (
            "zero_rated",
            "cbc:TaxExemptionReason>",
            "cbc:Other>",
            &said::EXEMPTION_REASON,
            "TaxExemptionReasonCheck",
        ),
        (
            "zero_rated",
            ">302<",
            ">308<",
            &said::EXEMPTION_CODE,
            "TaxExemptionReasonCodeCheck",
        ),
        (
            "zero_rated",
            ">302<",
            ">339<",
            &said::EXEMPTION_CODE,
            "TaxExemptionReasonCodeCheck",
        ),
        (
            "zero_rated",
            ">ISTISNA<",
            ">SATIS<",
            &said::EXEMPTION_TYPE,
            "TaxExemptionReasonCodeCheck",
        ),
        (
            "zero_rated",
            ">302<",
            ">801<",
            &said::SPECIAL_BASE_TYPE,
            "TaxExemptionReasonCodeCheck",
        ),
        (
            "zero_rated",
            ">302<",
            ">701<",
            &said::REGISTERED_EXPORT_TYPE,
            "TaxExemptionReasonCodeCheck",
        ),
        (
            "code_555",
            ">SATIS<",
            ">ISTISNA<",
            &said::NOT_555_HERE,
            "DemirbasKDVTaxExemptionCheck",
        ),
        (
            "zero_rated",
            ">302<",
            ">555<",
            &said::NO_555_AT_ZERO,
            "DemirbasKDVTaxExemptionCheck",
        ),
        (
            "return",
            ">SUP2026000000001<",
            ">SUP-1<",
            &said::ORIGINAL,
            "IADEInvioceCheck",
        ),
        (
            "return",
            "cbc:DocumentTypeCode>",
            "cbc:Other>",
            &said::ORIGINAL,
            "IADEInvioceCheck",
        ),
        (
            "public_body",
            ">TR33",
            ">DE33",
            &said::IBAN,
            "KamuFaturaCheck",
        ),
        (
            "sale_company",
            r#" unitCode="C62""#,
            "",
            &said::UNIT,
            "InvoicedQuantityCheck",
        ),
        (
            "export",
            ">EXPORT<",
            "><",
            &said::EXPORT_BUYER,
            "IhracatYolcuBeraberCheck",
        ),
        (
            "export",
            "cbc:RegistrationName>",
            "cbc:Other>",
            &said::EXPORT_TITLE,
            "OfficelTitleCheck",
        ),
        (
            "export",
            ">Kozyatagi<",
            "><",
            &said::EXPORT_TAX_OFFICE,
            "PartyVDCheck",
        ),
        (
            "export",
            "cac:DeliveryTerms>",
            "cac:Other>",
            &said::INCOTERM,
            "LineDeliveryCheck",
        ),
        (
            "export",
            "cac:DeliveryAddress>",
            "cac:Other>",
            &said::EXPORT_ADDRESS,
            "LineDeliveryCheck",
        ),
        (
            "export",
            "cac:ShipmentStage>",
            "cac:Other>",
            &said::TRANSPORT_MODE,
            "LineDeliveryCheck",
        ),
        (
            "export",
            "cbc:RequiredCustomsID>",
            "cbc:Other>",
            &said::CUSTOMS_CODE,
            "LineDeliveryCheck",
        ),
        (
            "export",
            ">CIF<",
            ">ZZZ<",
            &said::INCOTERM_CODE,
            "DeliveryCodeCheck",
        ),
        (
            "export",
            "<cbc:TransportModeCode>3<",
            "<cbc:TransportModeCode>12<",
            &said::TRANSPORT_MODE_CODE,
            "DeliveryCodeCheck",
        ),
        (
            "despatch_driver",
            ">SEVK<",
            ">MATBUDAN<",
            &said::PRINTED_NOTE,
            "DespatchAdviceTypeCodeCheck",
        ),
        (
            "despatch_driver",
            "<cbc:ActualDespatchDate>2026",
            "<cbc:ActualDespatchDate>",
            &said::DESPATCH_DAY,
            "DespatchDateCheck",
        ),
        (
            "despatch_driver",
            "cbc:ActualDespatchTime>",
            "cbc:Other>",
            &said::DESPATCH_TIME,
            "DespatchTimeCheck",
        ),
        (
            "despatch_driver",
            district,
            "",
            &said::DESPATCH_DISTRICT,
            "DespatchAddressCheck",
        ),
        (
            "despatch_driver",
            "<cbc:CityName>Izmir</cbc:CityName>",
            "",
            &said::DESPATCH_CITY,
            "DespatchAddressCheck",
        ),
        (
            "despatch_driver",
            "cac:Country>",
            "cac:Other>",
            &said::DESPATCH_COUNTRY,
            "DespatchAddressCheck",
        ),
        (
            "despatch_driver",
            ">35250<",
            ">95250<",
            &said::DESPATCH_ZIP,
            "DespatchAddressCheck",
        ),
        (
            "despatch_carrier",
            "cac:CarrierParty>",
            "cac:Other>",
            &said::CARRIER_OR_DRIVER,
            "DespatchCarrierDriverCheck",
        ),
        (
            "despatch_driver",
            "<cbc:FirstName>Mehmet</cbc:FirstName>",
            "",
            &said::DRIVER_FIRST_NAME,
            "DespatchCarrierDriverCheck",
        ),
        (
            "despatch_driver",
            "<cbc:FamilyName>Demir</cbc:FamilyName>",
            "",
            &said::DRIVER_FAMILY_NAME,
            "DespatchCarrierDriverCheck",
        ),
        (
            "despatch_driver",
            "cbc:NationalityID>",
            "cbc:Other>",
            &said::DRIVER_NUMBER,
            "DespatchCarrierDriverCheck",
        ),
        (
            "despatch_driver",
            "cac:TransportMeans>",
            "cac:Other>",
            &said::PLATE,
            "LicensePlateIDCheck",
        ),
        (
            "despatch_driver",
            r#" schemeID="PLAKA""#,
            "",
            &said::PLATE_SCHEME,
            "LicensePlateIDSchemeIDCheck",
        ),
        (
            "despatch_driver",
            ">34ABC34<",
            ">34 ABC 34<",
            &said::PLATE_SHAPE,
            "LicensePlateIDSchemeIDCheck",
        ),
        (
            "despatch_driver",
            r#""PLAKA">34ABC34<"#,
            r#""YABANCIPLAKA">34 ABC<"#,
            &said::FOREIGN_PLATE_SHAPE,
            "LicensePlateIDSchemeIDCheck",
        ),
        (
            "despatch_driver",
            ">2</cbc:DeliveredQuantity>",
            "></cbc:DeliveredQuantity>",
            &said::DELIVERED_QUANTITY,
            "DeliveredQuantityCheck",
        ),
        (
            "despatch_driver",
            r#" unitCode="KGM""#,
            "",
            &said::DELIVERED_UNIT,
            "DeliveredQuantityCheck",
        ),
        (
            "despatch_driver",
            "<cac:DespatchLine><cbc:ID>1<",
            "<cac:DespatchLine><cbc:ID>a<",
            &said::LINE_NUMBER,
            "DespatchLineIdCheck",
        ),
        (
            "despatch_driver",
            "<cbc:Name>BUFFER pH 7 buffer</cbc:Name>",
            "<cbc:Name> </cbc:Name>",
            &said::ITEM_NAME,
            "ItemNameCheck",
        ),
    ];
    for (name, from, to, rule, gib) in cases {
        let xml = find(&files, name);
        assert!(xml.contains(from), "{name} has no {from}: {xml}");
        let found = broken(&xml.replace(from, to))?;
        assert!(
            found.iter().any(|one| one.rule == rule),
            "{gib}: {name} with {from} as {to} is not refused by it: {found:?}"
        );
        assert_eq!(rule.name, gib);
        assert!(!rule.text.is_empty());
    }

    // What a person reads names the party and what is missing.
    let nameless = find(&files, "sale_person").replace("<cbc:FamilyName>Kaya</cbc:FamilyName>", "");
    let err = check::check(&nameless).expect_err("a person without a family name");
    assert_eq!(err.code, "edocument.gib.person");
    assert_eq!(err.params["about"], "Ada Kaya");
    assert_eq!(
        err.params["rule"],
        "PartyIdentificationPartyNamePersonCheck"
    );
    let unplaced = find(&files, "despatch_driver").replace(district, "");
    let err = despatch::check(&unplaced).expect_err("no district");
    assert_eq!(err.code, "edocument.gib.despatch_district");
    assert_eq!(err.params["about"], "Deniz Su A.S.");
    assert!(rules::broken("not a file").is_err());
    Ok(())
}

/// What the file cannot go without is asked for before a number is taken,
/// naming the partner and the field.
#[tokio::test]
async fn a_missing_field_is_asked_for_before_the_number_is_taken() -> Result<()> {
    let world = ready().await?;
    let card = |partner: String, change: serde_json::Value| {
        let handle = world.handle.clone();
        async move {
            let now = xlarge_module_partners::actions::get(&handle, &partner).await?;
            let mut change = change;
            change["version"] = json!(now.version);
            xlarge_module_partners::actions::update(
                &handle,
                &partner,
                serde_json::from_value(change).expect("a change"),
            )
            .await
        }
    };
    let buyer = partner(&world, json!({ "name": "Ada Kaya", "kind": "both" })).await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    let waiting = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;

    let refused = |err: &AppError, code: &str, field: &str| {
        assert_eq!(err.code, code);
        assert_eq!(err.field.as_deref(), Some(field), "{code}");
    };
    for (code, field, change) in [
        (
            "invoice.file_needs_own_name",
            "legalName",
            json!({ "legalName": "Acme" }),
        ),
        (
            "invoice.file_needs_own_tax_number",
            "taxNumber",
            json!({ "taxNumber": "10000000146" }),
        ),
        (
            "invoice.file_needs_own_city",
            "city",
            json!({ "city": "Istanbul" }),
        ),
        (
            "invoice.file_needs_own_district",
            "district",
            json!({ "district": "Kadikoy" }),
        ),
        (
            "invoice.file_needs_own_person",
            "firstName",
            json!({ "firstName": "Can", "familyName": "Ak" }),
        ),
    ] {
        let err = issue(&world, &waiting, None).await.expect_err(code);
        refused(&err, code, field);
        seller(&world, change).await?;
    }
    for (code, field, change) in [
        (
            "invoice.file_needs_tax_number",
            "taxNumber",
            json!({ "taxNumber": "10000000146" }),
        ),
        (
            "invoice.file_needs_city",
            "city",
            json!({ "city": "Izmir" }),
        ),
        (
            "invoice.file_needs_district",
            "district",
            json!({ "district": "Konak" }),
        ),
        (
            "invoice.file_needs_first_name",
            "firstName",
            json!({ "firstName": "Ada" }),
        ),
        (
            "invoice.file_needs_family_name",
            "familyName",
            json!({ "familyName": "Kaya" }),
        ),
    ] {
        let err = issue(&world, &waiting, None).await.expect_err(code);
        refused(&err, code, field);
        assert_eq!(err.params["partner"], "Ada Kaya", "{code}");
        card(buyer.clone(), change).await?;
    }
    let issued = issue(&world, &waiting, None).await?;
    assert_eq!(
        issued.row.number.as_deref(),
        Some("EFT2026000000001"),
        "the refusals took no number"
    );
    assert_eq!(issued.row.customer_district.as_deref(), Some("Konak"));

    // The copy stays: a partner who moves changes no issued file.
    let before = file(&world, &issued).await?;
    card(
        buyer.clone(),
        json!({ "district": "Bornova", "firstName": "Eda" }),
    )
    .await?;
    let again = invoices::get(&world.handle, &issued.row.id).await?;
    assert_eq!(file(&world, &again).await?, before);

    // No VAT needs a reason, and a return a number an e-invoice has.
    let zero = draft(&world, &buyer, None, &[(None, "KDV0", None)]).await?;
    let err = issue(&world, &zero, None).await.expect_err("no reason");
    refused(&err, "invoice.file_needs_exemption", "lines");
    let back = sent_back(&world, &buyer, "A-17").await?;
    let err = issue(&world, &back, None)
        .await
        .expect_err("a paper number");
    refused(&err, "invoice.file_needs_original", "refersToNumber");
    assert_eq!(err.params["number"], "A-17");
    let misplaced = position(&world, "Wrong 555", "KDV0", "555").await?;
    receives(&world, &buyer, Some("temel"), Some(&misplaced), None).await?;
    let wrong = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;
    let err = issue(&world, &wrong, None)
        .await
        .expect_err("555 with no VAT");
    refused(&err, "invoice.file_refuses_exemption", "lines");

    // An export is asked for what its file needs.
    let abroad = partner(&world, json!({ "name": "Rhein Labor", "kind": "customer" })).await?;
    receives(&world, &abroad, None, None, Some("DE")).await?;
    let plain = draft(
        &world,
        &abroad,
        Some("EUR"),
        &[(Some("PLAIN"), "KDV0", None)],
    )
    .await?;
    let terms = |incoterm: Option<&'static str>, mode: &'static str| {
        let (ctx, handle, id) = (&world.ctx, &world.handle, plain.row.id.clone());
        async move {
            let now = invoices::get(handle, &id).await?;
            rounding::set_incoterm(
                ctx,
                serde_json::from_value(json!({
                    "id": id, "version": now.row.version, "incoterm": incoterm,
                    "transportMode": mode,
                }))
                .expect("the terms"),
            )
            .await
        }
    };
    let err = terms(Some("CIF"), "99").await.expect_err("no such mode");
    refused(&err, "invoice.no_such_transport_mode", "transportMode");
    terms(Some("CIF"), "").await?;
    let err = issue(&world, &plain, Some("47"))
        .await
        .expect_err("tax office");
    refused(&err, "invoice.file_needs_own_tax_office", "taxOffice");
    seller(&world, json!({ "taxOffice": "Kozyatagi" })).await?;
    let err = issue(&world, &plain, Some("47")).await.expect_err("mode");
    refused(&err, "invoice.file_needs_transport_mode", "transportMode");
    terms(None, "3").await?;
    let err = issue(&world, &plain, Some("47")).await.expect_err("terms");
    refused(&err, "invoice.file_needs_incoterm", "incoterm");
    terms(Some("CIF"), "3").await?;
    let err = issue(&world, &plain, Some("47")).await.expect_err("city");
    refused(&err, "invoice.file_needs_city", "city");
    card(abroad, json!({ "city": "Cologne" })).await?;
    let err = issue(&world, &plain, Some("47"))
        .await
        .expect_err("customs code");
    refused(&err, "invoice.file_needs_customs_code", "lines");
    Ok(())
}

/// An export of goods whose total is rounded to cash: every line of its file is
/// goods with a customs code, so the difference stands in the totals, where the
/// authority's guide has a place for it.
#[tokio::test]
async fn an_export_rounded_to_cash_says_so_in_its_totals() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    rounding::set(
        &world.ctx,
        serde_json::from_value(json!({ "enabled": true, "step": "1.00", "account": "679" }))
            .expect("a setting"),
    )
    .await?;
    let abroad = partner(
        &world,
        json!({ "name": "Rhein Labor", "kind": "customer", "city": "Cologne" }),
    )
    .await?;
    receives(&world, &abroad, None, None, Some("DE")).await?;
    let goods = draft(&world, &abroad, Some("EUR"), &[]).await?;
    invoices::add_line(
        &world.ctx,
        serde_json::from_value(json!({
            "id": goods.row.id, "product": "BUFFER", "qty": "1", "unitPrice": "10.25",
            "vatCode": "KDV0",
        }))
        .expect("a line"),
    )
    .await?;
    let goods = invoices::get(&world.handle, &goods.row.id).await?;
    rounding::set_incoterm(
        &world.ctx,
        serde_json::from_value(json!({
            "id": goods.row.id, "version": goods.row.version,
            "incoterm": "CIF", "transportMode": "3",
        }))
        .expect("the terms"),
    )
    .await?;
    let sent = issue(&world, &goods, Some("47.5")).await?;
    assert_eq!(sent.row.rounding, d("-0.25"));
    assert_eq!(sent.gross, d("10"));
    let xml = file(&world, &sent).await?;
    assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);
    assert_eq!(xml.matches("<cac:InvoiceLine>").count(), 1, "{xml}");
    for total in [
        r#"<cbc:TaxExclusiveAmount currencyID="EUR">10.25<"#,
        r#"<cbc:TaxInclusiveAmount currencyID="EUR">10.25<"#,
        r#"<cbc:PayableRoundingAmount currencyID="EUR">-0.25<"#,
        r#"<cbc:PayableAmount currencyID="EUR">10.00<"#,
    ] {
        assert!(xml.contains(total), "{total}\n{xml}");
    }
    Ok(())
}

/// A despatch advice is asked for the same way: before its number is taken.
#[tokio::test]
async fn a_despatch_asks_for_what_the_file_needs() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = partner(
        &world,
        json!({ "name": "Deniz Su", "kind": "customer", "taxNumber": "1111111114",
                "city": "Izmir", "district": "Konak" }),
    )
    .await?;
    let id = shipped(&world, &buyer).await?;
    let ask = |change: fn(&mut Ask)| {
        let mut ask = driven(&id);
        change(&mut ask);
        despatch::file(&world.ctx, ask)
    };
    let err = ask(|_| {}).await.expect_err("no postcode");
    assert_eq!(err.code, "edocument.despatch_needs_zip");
    assert_eq!(err.params["partner"], "Deniz Su");
    let now = xlarge_module_partners::actions::get(&world.handle, &buyer).await?;
    xlarge_module_partners::actions::update(
        &world.handle,
        &buyer,
        serde_json::from_value(json!({ "version": now.version, "zip": "35250" })).expect("one"),
    )
    .await?;
    let nobody = despatch::file(
        &world.ctx,
        Ask {
            id: id.clone(),
            ..Ask::default()
        },
    )
    .await
    .expect_err("nobody carries it");
    assert_eq!(nobody.code, "edocument.despatch_needs_carrier");
    let err = ask(|ask| ask.driver_number = None)
        .await
        .expect_err("half a driver");
    assert_eq!(err.code, "edocument.despatch_needs_driver");
    let err = ask(|ask| ask.plate = None).await.expect_err("no plate");
    assert_eq!(err.code, "edocument.despatch_needs_plate");
    let err = ask(|ask| ask.carrier_name = Some("Kargo".into()))
        .await
        .expect_err("no number");
    assert_eq!(err.code, "edocument.despatch_needs_carrier_number");
    let err = ask(|ask| ask.time = Some("late".into()))
        .await
        .expect_err("no hour");
    assert_eq!(err.code, "edocument.bad_time");
    let written = ask(|_| {}).await?;
    assert_eq!(written.number, "EIR2026000000001", "the refusals took none");
    Ok(())
}

/// An export that names neither its terms nor how it travels is asked for
/// both, and takes no number until every field its file needs is there.
#[tokio::test]
async fn an_export_with_no_terms_is_asked_for_them() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let abroad = partner(
        &world,
        json!({ "name": "Rhein Labor", "kind": "customer", "city": "Cologne" }),
    )
    .await?;
    receives(&world, &abroad, None, None, Some("DE")).await?;
    let goods = draft(&world, &abroad, None, &[(Some("BUFFER"), "KDV0", None)]).await?;
    let err = issue(&world, &goods, None).await.expect_err("no terms");
    assert_eq!(err.code, "invoice.file_needs_incoterm");
    let terms = |mode: Option<&'static str>| {
        let (ctx, handle, id) = (&world.ctx, &world.handle, goods.row.id.clone());
        async move {
            let now = invoices::get(handle, &id).await?;
            rounding::set_incoterm(
                ctx,
                serde_json::from_value(json!({
                    "id": id, "version": now.row.version, "incoterm": "FOB",
                    "transportMode": mode,
                }))
                .expect("the terms"),
            )
            .await
        }
    };
    terms(None).await?;
    let err = issue(&world, &goods, None).await.expect_err("no mode");
    assert_eq!(err.code, "invoice.file_needs_transport_mode");
    terms(Some("1")).await?;
    let sent = issue(&world, &goods, None).await?;
    assert_eq!(sent.row.number.as_deref(), Some("EXP2026000000001"));
    assert_eq!(sent.row.sold_abroad.as_deref(), Some("goods"));
    let xml = file(&world, &sent).await?;
    assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);

    // Goods and a service on one invoice go with the goods.
    let both = draft(
        &world,
        &abroad,
        None,
        &[
            (Some("ADVICE"), "KDV0", None),
            (Some("BUFFER"), "KDV0", None),
        ],
    )
    .await?;
    let err = issue(&world, &both, None).await.expect_err("goods too");
    assert_eq!(err.code, "invoice.file_needs_incoterm");
    Ok(())
}

/// A service sold abroad passes no customs: it is an e-Archive invoice with
/// exemption 302 and is not asked for delivery terms, and a company in a free
/// zone that receives e-invoices gets a basic one. A line nobody can tell from
/// goods is asked about.
#[tokio::test]
async fn a_service_sold_abroad_is_not_an_export_of_goods() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let abroad = partner(
        &world,
        json!({ "name": "Rhein Labor", "kind": "customer", "taxNumber": "1111111114",
                "city": "Mersin", "district": "Akdeniz" }),
    )
    .await?;
    receives(&world, &abroad, None, None, Some("DE")).await?;
    let advice = &[(Some("ADVICE"), "KDV0", None)];
    let service = draft(&world, &abroad, None, advice).await?;
    let service = issue(&world, &service, None).await?;
    assert_eq!(service.row.profile.as_deref(), Some("earsiv"));
    assert_eq!(service.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(service.row.sold_abroad.as_deref(), Some("service"));
    assert_eq!(service.lines[0].row.exemption_code.as_deref(), Some("302"));
    let xml = file(&world, &service).await?;
    assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);
    let read = check::check(&xml)?;
    assert_eq!(read.profile, "EARSIVFATURA");
    assert_eq!(read.type_code, "ISTISNA");
    assert!(
        xml.contains(r#"<cbc:ID schemeID="VKN">2222222222</cbc:ID>"#),
        "{xml}"
    );

    receives(&world, &abroad, Some("temel"), None, Some("DE")).await?;
    let zone = draft(&world, &abroad, None, advice).await?;
    let zone = issue(&world, &zone, None).await?;
    assert_eq!(zone.row.profile.as_deref(), Some("efatura"));
    let xml = file(&world, &zone).await?;
    assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);
    let read = check::check(&xml)?;
    assert_eq!(read.profile, "TEMELFATURA");
    assert_eq!(read.type_code, "ISTISNA");
    assert!(
        xml.contains(r#"<cbc:ID schemeID="VKN">1111111114</cbc:ID>"#),
        "{xml}"
    );

    let unsaid = draft(&world, &abroad, None, &[(None, "KDV0", None)]).await?;
    let err = issue(&world, &unsaid, None).await.expect_err("which");
    assert_eq!(err.code, "invoice.file_needs_goods_or_service");
    assert_eq!(err.field.as_deref(), Some("lines"));
    assert_eq!(err.params["line"], "Sampling & analysis");
    Ok(())
}

/// The whole way out of the refusal of a line without VAT: it says to give the
/// partner a fiscal position with an exemption code, and a position with
/// nothing but that code is enough. The draft that was refused is issued.
#[tokio::test]
async fn a_position_with_an_exemption_code_answers_for_a_line_without_vat() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    let zero = draft(
        &world,
        &buyer,
        None,
        &[(None, "KDV0", None), (None, "KDV20", None)],
    )
    .await?;
    let err = issue(&world, &zero, None).await.expect_err("no reason");
    assert_eq!(err.code, "invoice.file_needs_exemption");
    assert_eq!(err.params["partner"], "Deniz Su");

    let exempt = fiscal::save(
        &world.handle,
        serde_json::from_value(json!({ "name": "Free zone", "exemptionCode": "211" }))
            .expect("one"),
    )
    .await?;
    receives(&world, &buyer, Some("temel"), Some(&exempt.id), None).await?;
    let issued = issue(&world, &zero, None).await?;
    assert_eq!(issued.lines[0].row.exemption_code.as_deref(), Some("211"));
    assert_eq!(issued.lines[1].row.exemption_code, None, "it has VAT");
    assert_eq!(issued.lines[1].row.vat_rate, d("20"));
    let xml = file(&world, &issued).await?;
    assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);

    // A new line at zero has it from the start.
    let next = draft(&world, &buyer, None, &[(None, "KDV0", None)]).await?;
    assert_eq!(next.lines[0].row.exemption_code.as_deref(), Some("211"));
    Ok(())
}

/// A free sample and a line discounted in full are at a rate above zero and
/// come to no VAT: the file asks for a reason there too. Beside a charged line
/// at the same rate there is VAT to show, and nothing is asked.
#[tokio::test]
async fn a_free_line_at_a_rate_above_zero_says_why_too() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    let free = |price: &'static str, discount: Option<&'static str>, paid: bool| {
        let (world, buyer) = (&world, &buyer);
        async move {
            let kept: &[(Option<&str>, &str, Option<&str>)] =
                if paid { &[(None, "KDV20", None)] } else { &[] };
            let draft = draft(world, buyer, None, kept).await?;
            invoices::add_line(
                &world.ctx,
                NewLine {
                    id: draft.row.id.clone(),
                    product: None,
                    description: Some("Free sample".into()),
                    qty: d("1"),
                    unit: None,
                    unit_price: d(price),
                    discount: discount.map(d),
                    vat_code: "KDV20".into(),
                    withholding_code: None,
                },
            )
            .await?;
            invoices::get(&world.handle, &draft.row.id).await
        }
    };
    let sample = free("0", None, false).await?;
    let given = free("50", Some("100"), false).await?;
    for waiting in [&sample, &given] {
        let err = issue(&world, waiting, None).await.expect_err("no reason");
        assert_eq!(err.code, "invoice.file_needs_exemption");
        assert_eq!(err.params["line"], "Free sample");
    }
    let beside = free("0", None, true).await?;
    let beside = issue(&world, &beside, None).await?;
    let xml = file(&world, &beside).await?;
    assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);

    let reason = fiscal::save(
        &world.handle,
        serde_json::from_value(json!({ "name": "Samples", "exemptionCode": "351" })).expect("one"),
    )
    .await?;
    receives(&world, &buyer, Some("temel"), Some(&reason.id), None).await?;
    for waiting in [&sample, &given] {
        let issued = issue(&world, waiting, None).await?;
        assert_eq!(issued.lines[0].row.exemption_code.as_deref(), Some("351"));
        assert_eq!(issued.lines[0].row.vat_rate, d("20"), "the rate stays");
        let xml = file(&world, &issued).await?;
        assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);
        assert_eq!(check::check(&xml)?.type_code, "SATIS");
    }
    Ok(())
}

/// Combinations the authority refuses are refused before a number is taken:
/// 555 to a public body or beside a line without VAT; a withheld line on a
/// registered export; 702 without the buyer's permit line.
#[tokio::test]
async fn what_the_authority_refuses_together_takes_no_number() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    world
        .handle
        .conn()
        .query("CREATE invoice_withholding SET code = '601', name = 'works', fraction = 0.4dec;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    let asset = position(&world, "Fixed assets", "KDV20", "555").await?;
    receives(&world, &buyer, Some("kamu"), Some(&asset), None).await?;
    let fixed = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;
    let err = issue(&world, &fixed, None)
        .await
        .expect_err("a public body");
    assert_eq!(err.code, "invoice.file_refuses_555");

    receives(&world, &buyer, Some("temel"), Some(&asset), None).await?;
    let beside = draft(
        &world,
        &buyer,
        None,
        &[(None, "KDV20", None), (None, "KDV0", None)],
    )
    .await?;
    // The line without VAT is asked for its own reason first, and any reason
    // still leaves 555 beside a zero.
    let err = issue(&world, &beside, None).await.expect_err("a zero");
    assert_eq!(err.code, "invoice.file_needs_exemption");
    world
        .handle
        .conn()
        .query("UPDATE invoice_line SET exemption_code = '351' WHERE vat_code = 'KDV0'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    fiscal::map_tax(
        &world.handle,
        serde_json::from_value(json!({
            "position": asset, "fromCode": "KDV0", "toCode": "KDV0", "exemptionCode": "351",
        }))
        .expect("a map"),
    )
    .await?;
    let err = issue(&world, &beside, None)
        .await
        .expect_err("beside a zero");
    assert_eq!(err.code, "invoice.file_refuses_555");

    rounding::set(
        &world.ctx,
        serde_json::from_value(json!({ "enabled": true, "step": "1.00", "account": "679" }))
            .expect("a setting"),
    )
    .await?;
    // Cash rounding is no line without VAT: the totals carry it.
    let sold = issue(&world, &fixed, None).await?;
    assert_eq!(sold.row.rounding, d("0.40"));
    rounding::set(
        &world.ctx,
        serde_json::from_value(json!({ "enabled": false, "step": "0.01" })).expect("a setting"),
    )
    .await?;

    let holder = company(&world, "Holding", "5555555553").await?;
    receives(&world, &holder, Some("temel"), None, None).await?;
    let held = draft(&world, &holder, None, &[(None, "KDV20", Some("601"))]).await?;
    let held = for_export(&world, &held).await?;
    let err = issue(&world, &held, None).await.expect_err("withheld");
    assert_eq!(err.code, "invoice.file_refuses_withheld_export");

    let exporter = company(&world, "Exporter", "6666666667").await?;
    let permit = position(&world, "Under permit", "KDV0", "702").await?;
    receives(&world, &exporter, Some("temel"), Some(&permit), None).await?;
    let permitted = draft(&world, &exporter, None, &[(Some("BUFFER"), "KDV20", None)]).await?;
    let permitted = for_export(&world, &permitted).await?;
    let err = issue(&world, &permitted, None).await.expect_err("702");
    assert_eq!(err.code, "invoice.file_refuses_702");
    let numbered = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;
    let numbered = issue(&world, &numbered, None).await?;
    assert_eq!(
        numbered.row.number.as_deref(),
        Some("EFT2026000000002"),
        "the refusals took no number"
    );
    Ok(())
}

/// The checker knows what 702 asks of every line of a registered export.
#[tokio::test]
async fn the_checker_asks_for_the_permit_line_of_702() -> Result<()> {
    let world = ready().await?;
    let files = files(&world).await?;
    let registered = find(&files, "registered_export");
    let bare = registered.replace(">701<", ">702<");
    let breaks = |xml: &str, rule: &Rule| -> Result<bool> {
        Ok(broken(xml)?.iter().any(|one| one.rule == rule))
    };
    assert!(breaks(&bare, &said::PERMIT_LINE)?);
    let shipment = |customs: &str, scheme: &str, line: &str| {
        bare.replace(
            "</cbc:LineExtensionAmount><cac:TaxTotal>",
            &format!(
                r#"</cbc:LineExtensionAmount><cac:Delivery><cac:Shipment><cbc:ID>1</cbc:ID><cac:GoodsItem><cbc:RequiredCustomsID>{customs}</cbc:RequiredCustomsID></cac:GoodsItem><cac:TransportHandlingUnit><cac:CustomsDeclaration><cbc:ID>1</cbc:ID><cac:IssuerParty><cac:PartyIdentification><cbc:ID schemeID="{scheme}">{line}</cbc:ID></cac:PartyIdentification></cac:IssuerParty></cac:CustomsDeclaration></cac:TransportHandlingUnit></cac:Shipment></cac:Delivery><cac:TaxTotal>"#
            ),
        )
    };
    let whole = shipment("382200000000", "ALICIDIBSATIRKOD", "12345678901");
    assert_ne!(whole, bare);
    assert!(broken(&whole)?.is_empty(), "{:?}", broken(&whole)?);
    for (customs, scheme, line) in [
        ("3822", "ALICIDIBSATIRKOD", "12345678901"),
        ("382200000000", "ALICIDIBSATIRKOD", "123"),
        ("382200000000", "SATICIDIBSATIRKOD", "12345678901"),
    ] {
        assert!(breaks(
            &shipment(customs, scheme, line),
            &said::PERMIT_LINE
        )?);
    }
    assert!(breaks(
        &shipment("382200000000", "VKN", "12345678901"),
        &said::PERMIT_SCHEME
    )?);
    Ok(())
}

/// The draft copied a city and no district, as every one did before the field
/// was there. The customer has moved since: the address on the file is one
/// address, the one on the card at issue, and never the district of one with
/// the city of the other.
#[tokio::test]
async fn an_address_is_taken_whole_or_not_at_all() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    let before = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;
    let copied = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;
    assert_eq!(copied.row.customer_district.as_deref(), Some("Konak"));
    raw(
        &world,
        "UPDATE type::record('invoice', $id) SET customer_district = NONE, version += 1",
        &before.row.id,
    )
    .await?;
    let moved = "UPDATE type::record('partner', $id) SET address = 'Ataturk Bulvari 5',
                 city = 'Ankara', district = 'Cankaya', version += 1";
    raw(&world, moved, &buyer).await?;

    let taken = issue(&world, &before, None).await?;
    let place = |invoice: &Invoice| {
        [
            &invoice.row.customer_address,
            &invoice.row.customer_district,
            &invoice.row.customer_city,
        ]
        .map(|part| part.clone().unwrap_or_default())
    };
    assert_eq!(place(&taken), ["Ataturk Bulvari 5", "Cankaya", "Ankara"]);
    // A copy that was whole is what the invoice was written for, and stays.
    let kept = issue(&world, &copied, None).await?;
    assert_eq!(place(&kept), ["Kordon 1", "Konak", "Izmir"]);

    // A card that cannot give a whole address gives nothing of it.
    let partial = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;
    raw(
        &world,
        "UPDATE type::record('invoice', $id) SET customer_district = NONE, version += 1",
        &partial.row.id,
    )
    .await?;
    raw(
        &world,
        "UPDATE type::record('partner', $id) SET city = NONE, district = 'Cesme', version += 1",
        &buyer,
    )
    .await?;
    let refused = issue(&world, &partial, None)
        .await
        .expect_err("no whole address anywhere");
    assert_eq!(refused.code, "invoice.file_needs_district");
    Ok(())
}

pub(super) async fn raw(world: &World, sql: &str, id: &str) -> Result<()> {
    world
        .handle
        .conn()
        .query(sql.to_string())
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

/// The file is the one that was issued: neither party's card changes it.
#[tokio::test]
async fn an_issued_file_is_the_same_bytes_for_ever() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let person = partner(
        &world,
        json!({
            "name": "Ayse Yilmaz", "kind": "customer", "taxNumber": "10000000146",
            "firstName": "Ayse", "familyName": "Yilmaz", "gln": "1234567890128",
            "address": "Kordon 1", "city": "Izmir", "district": "Konak",
        }),
    )
    .await?;
    receives(&world, &person, Some("temel"), None, None).await?;
    let sale = draft(&world, &person, None, &[(None, "KDV20", None)]).await?;
    let sale = issue(&world, &sale, None).await?;
    let first = file(&world, &sale).await?;
    assert!(first.contains("1234567890128"), "{first}");
    let note = notes::credit_note(
        &world.ctx,
        serde_json::from_value(json!({
            "invoice": sale.row.id, "lines": [{ "position": 1, "net": "10" }],
        }))
        .expect("a note"),
    )
    .await?;
    let identity = identity::get(&world.handle).await?;
    let credit = ubl::note_document(&note, &sale, &identity);

    raw(
        &world,
        "UPDATE type::record('partner', $id) SET name = 'Ayse Demir', family_name = 'Demir',
             tax_number = '10000000078', address = 'Yeni Yol 9', city = 'Ankara',
             district = 'Cankaya', gln = '4000000000006', version += 1",
        &person,
    )
    .await?;
    seller(
        &world,
        json!({
            "legalName": "Another Lab", "taxNumber": "1111111114", "taxOffice": "Ulus",
            "address": "Elsewhere 1", "city": "Ankara", "district": "Altindag",
        }),
    )
    .await?;
    let now = invoices::get(&world.handle, &sale.row.id).await?;
    assert_eq!(file(&world, &now).await?, first);
    let note = notes::get(&world.handle, &note.id).await?;
    let identity = identity::get(&world.handle).await?;
    assert_eq!(ubl::note_document(&note, &now, &identity), credit);
    Ok(())
}

/// 555 stands beside no line without VAT, and the cash-rounding line is one. So
/// the difference is said in the totals (`PayableRoundingAmount`), in each
/// currency at its own places, and the totals add up.
#[tokio::test]
async fn a_555_rounded_to_cash_says_so_in_its_totals() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    let asset = position(&world, "Fixed assets", "KDV20", "555").await?;
    receives(&world, &buyer, Some("ticari"), Some(&asset), None).await?;
    rounding::set(
        &world.ctx,
        serde_json::from_value(json!({ "enabled": true, "step": "1.00", "account": "679" }))
            .expect("a setting"),
    )
    .await?;
    for code in ["KWD", "JPY"] {
        raw(
            &world,
            "UPDATE currency SET in_use = true, version = version + 1 WHERE code = $id",
            code,
        )
        .await?;
    }
    // One at 10.125 with 20% VAT. Lira and euros round the net to two places.
    // Dinars have three (12.150, rounded to 12.000), and the file two. Yen have
    // none, and nothing to round.
    for (currency, net, gross, rounded, payable) in [
        (None, "10.13", "12.16", "-0.16", "12.00"),
        (Some("EUR"), "10.13", "12.16", "-0.16", "12.00"),
        (Some("KWD"), "10.13", "12.16", "-0.16", "12.00"),
        (Some("JPY"), "10", "12", "", "12"),
    ] {
        let sale = draft(&world, &buyer, currency, &[]).await?;
        invoices::add_line(
            &world.ctx,
            serde_json::from_value(json!({
                "id": sale.row.id, "description": "Press", "qty": "1", "unitPrice": "10.125",
                "vatCode": "KDV20",
            }))
            .expect("a line"),
        )
        .await?;
        let sold = issue(&world, &sale, currency.map(|_| "47.5")).await?;
        let xml = file(&world, &sold).await?;
        assert!(broken(&xml)?.is_empty(), "{:?}\n{xml}", broken(&xml)?);
        check::check(&xml)?;
        assert!(xml.contains(">555<"), "{xml}");
        assert_eq!(xml.matches("<cac:InvoiceLine>").count(), 1, "{xml}");
        let of = |tag: &str| {
            let at = xml.find(&format!("<cbc:{tag} "))?;
            let text = &xml[at + xml[at..].find('>')? + 1..];
            Some(&text[..text.find('<')?])
        };
        let what = currency.unwrap_or("TRY");
        assert_eq!(of("TaxExclusiveAmount"), Some(net), "{what}\n{xml}");
        assert_eq!(of("TaxInclusiveAmount"), Some(gross), "{what}\n{xml}");
        assert_eq!(of("PayableRoundingAmount").unwrap_or(""), rounded, "{what}");
        assert_eq!(of("PayableAmount"), Some(payable), "{what}\n{xml}");
        assert_eq!(
            d(gross)
                + if rounded.is_empty() {
                    d("0")
                } else {
                    d(rounded)
                },
            d(payable)
        );
        // The books take what the file says, in lira.
        let in_lira = |amount: Decimal| {
            let rate = d(currency.map_or("1", |_| "47.5"));
            xlarge_platform::money::Rounding::HalfUp.apply(amount * rate, 2)
        };
        let posted = published::to_post(&world.ctx, "Europe/Istanbul").await?;
        let of = |kind: &str| {
            let document = format!("{kind}:{}", sold.row.id);
            posted.iter().find(|one| one.document == document)
        };
        let books = of("invoice").expect("the invoice is posted");
        assert_eq!(books.gross, in_lira(d(gross)), "{what}");
        assert_eq!(books.vat, in_lira(d(gross) - d(net)), "{what}");
        let off = of("rounding").map_or(Decimal::ZERO, |one| one.gross);
        assert_eq!(books.gross - off, in_lira(d(payable)), "{what}");
    }
    Ok(())
}

/// A sale with a special tax base is a type of invoice this product does not
/// write yet, and the refusal says so, naming the line and the code.
#[tokio::test]
async fn a_special_tax_base_is_refused_as_not_written_yet() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    for code in ["801", "812"] {
        let base = position(&world, &format!("Base {code}"), "KDV20", code).await?;
        receives(&world, &buyer, Some("temel"), Some(&base), None).await?;
        let sale = draft(&world, &buyer, None, &[(None, "KDV20", None)]).await?;
        let err = issue(&world, &sale, None)
            .await
            .expect_err("a special base");
        assert_eq!(err.code, "invoice.file_refuses_special_base");
        assert_eq!(err.params["code"], code);
        assert_eq!(err.params["line"], "Sampling & analysis");
    }
    Ok(())
}
