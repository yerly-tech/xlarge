//! One issued invoice, so a payment test can record what the customer paid.
//! The setup is the invoice module's own: a customer, a price and a line.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::Result;

pub struct Issued {
    pub id: String,
    pub open: Decimal,
    pub places: i64,
    pub currency: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

/// The tables an invoice and a quote are kept in, and what they need.
pub async fn tables(handle: &Handle) -> Result<()> {
    xlarge_module_partners::migrate(handle).await?;
    xlarge_module_uom::migrate(handle).await?;
    xlarge_module_tax::migrate(handle).await?;
    xlarge_module_currency::migrate(handle).await?;
    xlarge_module_products::migrate(handle).await?;
    xlarge_module_sales::migrate(handle).await?;
    xlarge_module_sales::extend(handle).await?;
    xlarge_module_invoice::migrate(handle).await?;
    xlarge_module_invoice::extend(handle).await?;
    Ok(())
}

/// Migrate the books this invoice needs and issue one for 1 × 1000 at KDV20.
pub async fn one_invoice(db: &Db, key: &str, ctx: &Ctx, handle: &Handle) -> Result<Issued> {
    an_invoice(db, key, ctx, handle, (None, "1000", "KDV20", None)).await
}

/// Migrate the books an invoice needs and issue one of one line: in
/// `currency` (the workspace's own when none), at `price` under `vat`, at
/// `rate` when it is another currency.
pub async fn an_invoice(
    db: &Db,
    key: &str,
    ctx: &Ctx,
    handle: &Handle,
    (currency, price, vat, rate): (Option<&str>, &str, &str, Option<&str>),
) -> Result<Issued> {
    xlarge_module_partners::migrate(handle).await?;
    xlarge_module_uom::migrate(handle).await?;
    xlarge_module_uom::actions::seed(handle).await?;
    xlarge_module_tax::migrate(handle).await?;
    xlarge_module_tax::actions::seed(handle).await?;
    xlarge_module_currency::migrate(handle).await?;
    xlarge_module_currency::actions::seed(handle).await?;
    if let Some(code @ ("JPY" | "KWD")) = currency {
        handle
            .conn()
            .query("UPDATE currency SET in_use = true, version += 1 WHERE code = $code")
            .bind(("code", code.to_owned()))
            .await?
            .check()?;
    }
    xlarge_module_products::migrate(handle).await?;
    xlarge_module_sales::migrate(handle).await?;
    xlarge_module_sales::extend(handle).await?;
    xlarge_module_sales::actions::seed(handle).await?;
    xlarge_module_invoice::migrate(handle).await?;
    xlarge_module_invoice::extend(handle).await?;
    xlarge_module_invoice::seed(handle).await?;
    for module in ["partners", "sales", "invoice"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let customer = xlarge_module_partners::actions::create(
        handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:product_visit SET product = product:visit,
                 price = 1000dec, vat = 'KDV20';",
        )
        .await?
        .check()?;
    // What every file carries: the seller, and why a line has no VAT.
    xlarge_module_invoice::identity::set(
        ctx,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    let untaxed = xlarge_module_invoice::fiscal::save(
        handle,
        serde_json::from_value(json!({ "name": "Without VAT", "exemptionCode": "351" }))
            .expect("a position"),
    )
    .await?;
    xlarge_module_invoice::identity::set_partner_fiscal(
        ctx,
        serde_json::from_value(json!({
            "id": customer, "version": 0, "fiscalPosition": untaxed.id,
        }))
        .expect("a change"),
    )
    .await?;
    let draft = invoices::create(
        ctx,
        NewInvoice {
            partner: customer,
            currency: currency.map(str::to_string),
            payment_days: Some(30),
            note: None,
        },
    )
    .await?;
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
            vat_code: vat.into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(handle, &draft.row.id).await?;
    let issued = invoices::issue(
        ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: rate.map(d),
        },
    )
    .await?;
    Ok(Issued {
        id: issued.row.id,
        open: issued.open,
        places: issued.row.places,
        currency: issued.row.currency,
    })
}
