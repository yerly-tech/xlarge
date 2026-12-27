//! The declaration tag on a tax line (spec 178, A3).
//!
//! A rate carries a label. An invoice line copies it when the line is written.
//! Issued invoices are summed by that label and by currency, in whole minor
//! units. A line with no tag is left out. A draft is left out. Changing the
//! rate after the invoice was issued does not move the line. Reading the
//! report again adds nothing. The label is not a KDV-1 box.

use rust_decimal::Decimal;
use xlarge_module_invoice::grids::{self, TaxByTag};
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::{invoices, seed};
use xlarge_module_tax::actions as tax;
use xlarge_module_tax::model::Change;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<(Handle, Ctx, String)> {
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
    seed(&handle).await?;
    for module in ["partners", "sales", "invoice"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;
    crate::filing::untaxed(&ctx, &customer).await?;
    Ok((handle, ctx, customer))
}

async fn set_tag(handle: &Handle, code: &str, label: Option<&str>) -> Result<()> {
    let rate = tax::by_code(handle, code).await?.expect("the rate");
    tax::update(
        handle,
        Change {
            id: rate.id,
            version: rate.version,
            name: None,
            declaration_tag: Some(label.map(str::to_string)),
        },
    )
    .await?;
    Ok(())
}

async fn issue(ctx: &Ctx, customer: &str, lines: &[(&str, &str)]) -> Result<String> {
    let draft = invoices::create(
        ctx,
        NewInvoice {
            partner: customer.into(),
            currency: None,
            payment_days: Some(0),
            note: None,
        },
    )
    .await?;
    for (price, vat) in lines {
        invoices::add_line(
            ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d("1"),
                unit: None,
                unit_price: d(price),
                discount: None,
                vat_code: (*vat).into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    let draft = invoices::get(ctx.handle(), &draft.row.id).await?;
    let issued = invoices::issue(
        ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    Ok(issued.row.id)
}

fn row<'a>(rows: &'a [TaxByTag], tag: &str) -> &'a TaxByTag {
    rows.iter().find(|row| row.tag == tag).expect(tag)
}

#[tokio::test]
async fn issued_vat_is_summed_by_the_tag_the_line_copied() -> Result<()> {
    let (handle, ctx, customer) = ready().await?;
    set_tag(&handle, "KDV20", Some("satis-20")).await?;
    let first = issue(&ctx, &customer, &[("100", "KDV20"), ("50", "KDV0")]).await?;
    let copied = invoices::get(&handle, &first).await?;
    let tagged = copied
        .lines
        .iter()
        .find(|line| line.row.vat_code == "KDV20")
        .expect("the taxed line");
    assert_eq!(tagged.row.declaration_tag.as_deref(), Some("satis-20"));
    let plain = copied
        .lines
        .iter()
        .find(|line| line.row.vat_code == "KDV0")
        .expect("the untaxed line");
    assert_eq!(plain.row.declaration_tag, None);

    let once = grids::by_tag(&handle).await?;
    assert_eq!(once.len(), 1);
    assert_eq!(row(&once, "satis-20").currency, "TRY");
    assert_eq!(row(&once, "satis-20").base.to_string(), "100.00");
    assert_eq!(row(&once, "satis-20").vat.to_string(), "20.00");
    let twice = grids::by_tag(&handle).await?;
    assert_eq!(twice, once);

    set_tag(&handle, "KDV20", Some("satis-yeni")).await?;
    let stayed = invoices::get(&handle, &first).await?;
    let stayed = stayed
        .lines
        .iter()
        .find(|line| line.row.vat_code == "KDV20")
        .expect("the taxed line");
    assert_eq!(stayed.row.declaration_tag.as_deref(), Some("satis-20"));

    issue(&ctx, &customer, &[("100", "KDV20")]).await?;
    let draft = invoices::create(
        &ctx,
        NewInvoice {
            partner: customer,
            currency: None,
            payment_days: Some(0),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &ctx,
        NewLine {
            id: draft.row.id,
            product: None,
            description: Some("Not issued".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("999"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;

    let summed = grids::by_tag(&handle).await?;
    assert_eq!(summed.len(), 2);
    assert_eq!(row(&summed, "satis-20").base.to_string(), "100.00");
    assert_eq!(row(&summed, "satis-20").vat.to_string(), "20.00");
    assert_eq!(row(&summed, "satis-yeni").base.to_string(), "100.00");
    assert_eq!(row(&summed, "satis-yeni").vat.to_string(), "20.00");
    Ok(())
}
