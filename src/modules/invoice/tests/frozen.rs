//! An issued invoice never changes its amounts. Its total, what is
//! owed, its e-document file, what is posted and the VAT summed by
//! declaration tag stay what they were when it was issued, after the
//! workspace's tax policy changes and after the product a formula tax reads
//! changes. A draft keeps following both.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{
    Invoice, Issuing, NewInvoice, NewLine, NewReturn, NewReturnLine, ReceivableFilter,
};
use xlarge_module_invoice::{collections, grids, identity, invoices, published, tax_engine, ubl};
use xlarge_module_tax::model::{Change, NewRecord};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self as people, NewUser, Role};
use xlarge_platform::tenant;

pub(super) struct World {
    pub(super) handle: Handle,
    pub(super) ctx: Ctx,
    pub(super) customer: String,
}

pub(super) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

pub(super) async fn ready() -> Result<World> {
    ready_with(&[]).await
}

pub(super) async fn ready_with(extra: &[&str]) -> Result<World> {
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
    for module in ["partners", "sales", "invoice"]
        .into_iter()
        .chain(extra.iter().copied())
    {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    people::create_user(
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
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Ada Kaya", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;
    Ok(World {
        handle,
        ctx,
        customer,
    })
}

/// A draft of lines of (product, qty, price, VAT code).
pub(super) async fn draft(
    world: &World,
    lines: &[(Option<&str>, &str, &str, &str)],
) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: Some(0),
            note: None,
        },
    )
    .await?;
    for (product, qty, price, vat) in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: product.map(str::to_string),
                description: Some("Goods".into()),
                qty: d(qty),
                unit: None,
                unit_price: d(price),
                discount: None,
                vat_code: (*vat).into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    invoices::get(&world.handle, &draft.row.id).await
}

pub(super) async fn issue(world: &World, draft: &Invoice) -> Result<Invoice> {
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

/// Everything an issued invoice's amounts show up in.
#[derive(Debug, PartialEq)]
struct Seen {
    /// The screen: gross, net, VAT, open.
    screen: (Decimal, Decimal, Decimal, Decimal),
    /// The database's `owed` and `total`.
    database: (Decimal, Decimal),
    /// The receivables book: gross and open.
    book: (Decimal, Decimal),
    /// What is posted for the invoice: net, VAT, gross.
    posted: (Decimal, Decimal, Decimal),
    /// The VAT declared under the tag: base and VAT.
    declared: (Decimal, Decimal),
    /// The e-document file.
    file: String,
}

async fn seen(world: &World, id: &str, tag: &str) -> Result<Seen> {
    let invoice = invoices::get(&world.handle, id).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE owed FROM type::record('invoice', $id);
             SELECT VALUE total FROM type::record('invoice', $id);",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let owed: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    let total: Option<Decimal> = response.take(1).map_err(AppError::from)?;
    let book = collections::receivables(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        None,
    )
    .await?
    .rows
    .into_iter()
    .find(|row| row.id == id)
    .expect("the invoice is in the book");
    let posted = published::to_post(&world.ctx, "Europe/Istanbul")
        .await?
        .into_iter()
        .find(|entry| entry.document == format!("invoice:{id}"))
        .expect("the invoice is posted");
    let declared = grids::by_tag(&world.handle)
        .await?
        .into_iter()
        .find(|row| row.tag == tag)
        .expect("the tag is declared");
    let seller = identity::get(&world.handle).await?;
    Ok(Seen {
        screen: (invoice.gross, invoice.net, invoice.vat, invoice.open),
        database: (owed.expect("owed"), total.expect("total")),
        book: (book.gross, book.open),
        posted: (posted.net, posted.vat, posted.gross),
        declared: (declared.base, declared.vat),
        file: ubl::file(&world.handle, &invoice, &seller).await?,
    })
}

async fn tag_rate(handle: &Handle, code: &str, tag: &str) -> Result<()> {
    let rate = xlarge_module_tax::actions::by_code(handle, code)
        .await?
        .expect("the rate");
    xlarge_module_tax::actions::update(
        handle,
        Change {
            id: rate.id,
            version: rate.version,
            name: None,
            declaration_tag: Some(Some(tag.into())),
        },
    )
    .await?;
    Ok(())
}

/// Prices that include the VAT, rounded once: an issued invoice stays at
/// what it billed after the workspace goes back to excluded prices per line;
/// a draft follows the new policy.
#[tokio::test]
async fn an_issued_invoice_keeps_its_amounts_when_the_tax_policy_changes() -> Result<()> {
    let world = ready().await?;
    tag_rate(&world.handle, "KDV20", "satis-20").await?;
    tax_engine::set_policy(
        &world.ctx,
        tax_engine::PolicyChange {
            price_included: true,
            rounding: "total".into(),
        },
    )
    .await?;
    let lines = [(None, "1", "100", "KDV20"), (None, "1", "20", "KDV20")];
    let sold = issue(&world, &draft(&world, &lines).await?).await?;
    assert_eq!(
        (sold.gross, sold.net, sold.vat),
        (d("120.00"), d("100.00"), d("20.00"))
    );
    let before = seen(&world, &sold.row.id, "satis-20").await?;
    assert_eq!(
        before.screen,
        (d("120.00"), d("100.00"), d("20.00"), d("120.00"))
    );
    assert_eq!(before.database, (d("120.00"), d("120.00")));
    assert_eq!(before.book, (d("120.00"), d("120.00")));
    assert_eq!(before.posted, (d("100.00"), d("20.00"), d("120.00")));
    assert_eq!(
        before.declared,
        (d("100.00"), d("20.00")),
        "the declared VAT is the billed VAT"
    );

    tax_engine::set_policy(
        &world.ctx,
        tax_engine::PolicyChange {
            price_included: false,
            rounding: "line".into(),
        },
    )
    .await?;
    assert_eq!(seen(&world, &sold.row.id, "satis-20").await?, before);
    // A return after the change gives back what the line billed.
    let voucher = collections::start_return(
        &world.ctx,
        NewReturn {
            id: sold.row.id.clone(),
            document_kind: "expense_voucher".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    let back = collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: voucher.row.id.clone(),
            position: 1,
            qty: d("1"),
        },
    )
    .await?;
    assert_eq!(
        (back.net, back.vat, back.gross),
        (d("83.33"), d("16.67"), d("100.00"))
    );
    let follows = draft(&world, &lines).await?;
    assert_eq!(follows.gross, d("144.00"), "a draft follows today's policy");
    Ok(())
}

/// A formula tax that reads the product's weight: an issued invoice stays at
/// the VAT it billed after the product is weighed again; a draft takes the
/// new weight.
#[tokio::test]
async fn an_issued_invoice_keeps_its_amounts_when_the_product_changes() -> Result<()> {
    let world = ready().await?;
    xlarge_module_tax::actions::create(
        &world.handle,
        NewRecord {
            code: "MEAS".into(),
            name: "MEAS".into(),
            rate: d("20"),
            side: "sale".into(),
            declaration_tag: Some("olcu".into()),
            formula: Some("weight * quantity".into()),
        },
    )
    .await?;
    let made = xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "wgt-1".into(),
            name: "Weighed".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let weighed = xlarge_module_products::actions::update(
        &world.handle,
        &made.id,
        xlarge_module_products::model::Change {
            version: made.version,
            weight: Some(Some(d("1.5"))),
            ..Default::default()
        },
    )
    .await?;
    let lines = [(Some("wgt-1"), "2", "10", "MEAS")];
    let sold = issue(&world, &draft(&world, &lines).await?).await?;
    // 1.5 * 2 = 3.00 VAT on 20.00.
    assert_eq!((sold.net, sold.vat), (d("20.00"), d("3.00")));
    let before = seen(&world, &sold.row.id, "olcu").await?;
    assert_eq!(
        before.screen,
        (d("23.00"), d("20.00"), d("3.00"), d("23.00"))
    );
    assert_eq!(before.database, (d("23.00"), d("23.00")));
    assert_eq!(before.declared, (d("20.00"), d("3.00")));

    xlarge_module_products::actions::update(
        &world.handle,
        &made.id,
        xlarge_module_products::model::Change {
            version: weighed.version,
            weight: Some(Some(d("4"))),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(seen(&world, &sold.row.id, "olcu").await?, before);
    let follows = draft(&world, &lines).await?;
    assert_eq!(follows.vat, d("8.00"), "a draft reads today's product");
    Ok(())
}

/// An invoice issued before the file followed the tax authority's rules of
/// December 2026 has no `file_rules`: it keeps the file it was issued with. One
/// issued now says which rules, and nobody changes that afterwards.
#[tokio::test]
async fn an_invoice_issued_before_the_new_rules_keeps_its_file() -> Result<()> {
    let world = ready().await?;
    let sold = issue(&world, &draft(&world, &[(None, "2", "10", "KDV20")]).await?).await?;
    assert_eq!(sold.row.file_rules.as_deref(), Some("2026-12"));
    let seller = identity::get(&world.handle).await?;
    let now = ubl::document(&sold, &seller);
    assert!(
        now.contains("<cac:Country><cbc:IdentificationCode>TR<"),
        "{now}"
    );
    assert!(now.contains("</cbc:IdentificationCode><cbc:Name>"), "{now}");
    assert!(now.contains("<cbc:CitySubdivisionName>"), "{now}");

    let mut older = sold.clone();
    older.row.file_rules = None;
    let kept = ubl::document(&older, &seller);
    assert!(
        kept.contains(
            "<cac:Country><cbc:IdentificationCode>TR</cbc:IdentificationCode></cac:Country>"
        ),
        "{kept}"
    );
    assert!(!kept.contains("CitySubdivisionName"), "{kept}");
    // What a partner learns later is not in it either.
    older.row.customer_district = Some("Konak".into());
    assert_eq!(ubl::document(&older, &seller), kept);

    let err = world
        .handle
        .conn()
        .query("UPDATE type::record('invoice', $id) SET file_rules = NONE, version = version + 1")
        .bind(("id", sold.row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("an issued invoice's rules");
    assert_eq!(err.code, "invoice.frozen");

    // The schema applied again changes nothing.
    assert!(!xlarge_module_invoice::migrate(&world.handle).await?);
    let again = invoices::get(&world.handle, &sold.row.id).await?;
    assert_eq!(ubl::document(&again, &seller), now);
    Ok(())
}

/// The file of an invoice from before the rules is given as it was. When the
/// authority would refuse it, the file's answer and the invoice's own screen
/// say so, with what it lacks.
#[tokio::test]
async fn an_old_invoice_whose_file_is_not_whole_is_said_to_be() -> Result<()> {
    let world = ready().await?;
    let sold = issue(&world, &draft(&world, &[(None, "2", "10", "KDV20")]).await?).await?;
    let id = sold.row.id.clone();
    let ubl = async |id: &str| {
        let action = xlarge_module_invoice::actions::definitions()
            .into_iter()
            .find(|action| action.name == "invoice.ubl")
            .expect("the action");
        (action.handler)(world.ctx.clone(), serde_json::json!({ "id": id })).await
    };
    let as_older = async |more: &str| {
        world
            .handle
            .conn()
            .query(format!(
                "REMOVE EVENT IF EXISTS invoice_is_frozen_once_issued ON TABLE invoice;
                 UPDATE type::record('invoice', $id) SET file_rules = NONE{more},
                     version = version + 1;"
            ))
            .bind(("id", id.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map(|_| ())
            .map_err(AppError::from)
    };
    // One issued under them was held to them, and nothing is said.
    let screen = invoices::presented(&world.handle, &id).await?;
    assert!(screen.get("fileState").is_none(), "{screen}");
    assert_eq!(ubl(&id).await?["state"], "kept");
    // An old one that lacks nothing is as good.
    as_older("").await?;
    let screen = invoices::presented(&world.handle, &id).await?;
    assert!(screen.get("fileState").is_none(), "{screen}");
    assert_eq!(ubl(&id).await?["state"], "kept");

    as_older(", customer_tax_number = NONE").await?;
    let answer = ubl(&id).await?;
    assert_eq!(answer["state"], "incomplete");
    assert_eq!(
        answer["missing"][0]["code"],
        "invoice.file_needs_number_or_names"
    );
    let screen = invoices::presented(&world.handle, &id).await?;
    assert_eq!(screen["fileState"], "incomplete");
    assert_eq!(screen["fileMissing"], answer["missing"]);
    let (_, surface) = xlarge_module_invoice::SURFACES
        .iter()
        .find(|(name, _)| *name == "invoice.invoice")
        .expect("the screen");
    for part in [
        r#"rows = "/invoice/fileMissing""#,
        r#"field = "file_state""#,
    ] {
        assert!(surface.contains(part), "the screen has no {part}");
    }
    Ok(())
}
