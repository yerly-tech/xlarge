//! Counts the figures mail asks for (spec 178, ADR 0050).
//!
//! The platform names no sales, invoice or stock table. This file does, and
//! only the figure that was asked: a person narrowed away from a module does
//! not have its tables read.

use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::digest::{Asked, Figures, FiguresOf};
use xlarge_platform::error::{AppError, Result};

/// The one answer the host wires.
pub struct Host;

/// One process-wide answer. `wire` passes a reference to the platform.
pub static HOST: Host = Host;

impl FiguresOf for Host {
    fn figures<'a>(
        &'a self,
        ctx: &'a Ctx,
        since: &'a str,
        asked: Asked,
    ) -> futures::future::BoxFuture<'a, Result<Figures>> {
        Box::pin(async move { count(ctx, since, asked).await })
    }
}

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_platform::digest::wire(&HOST);
}

const SALES: &str = "SELECT count() AS n FROM sales_order \
     WHERE state = 'confirmed' AND confirmed_on >= $since";
/// A payment has no company of its own. The wall is the invoice it paid
/// (spec 189). `invoice_payment` select is open to every record session, so
/// the predicate has to be in the statement. The editor connection bypasses
/// table permissions. A payment given back whole is no collection.
const COLLECTIONS: &str = "SELECT count() AS n FROM invoice_payment \
     WHERE voided_at = NONE AND held > 0dec AND paid_on >= $since \
     AND ($xl_open = true OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)";
const OPEN_INVOICES: &str =
    "SELECT count() AS n FROM invoice WHERE state = 'issued' AND kind != 'return' AND owed > 0dec";
/// Those of the reader's companies, and those about no company.
const STOCK_ALERTS: &str = "SELECT count() AS n FROM notification \
     WHERE string::starts_with(code, 'stock.alert') \
     AND (company = NONE OR $xl_open = true OR company IN $xl_companies) GROUP ALL";

async fn count(ctx: &Ctx, since: &str, asked: Asked) -> Result<Figures> {
    let mut figures = Figures::default();
    if asked.sales {
        // `sales_order` is company-tagged. The editor connection bypasses
        // the table rule, so the predicate is what keeps the other company out.
        let sql = format!("{SALES}{READ_AND} GROUP ALL");
        figures.sales = Some(counted(ctx, &sql, Some(since)).await?);
    }
    if asked.collections {
        let sql = format!("{COLLECTIONS} GROUP ALL");
        figures.collections = Some(counted(ctx, &sql, Some(since)).await?);
    }
    if asked.open_invoices {
        let sql = format!("{OPEN_INVOICES}{READ_AND} GROUP ALL");
        // The invoice count is a company read. Stock alerts name a table
        // this session may not select (`PERMISSIONS NONE`), and stay on the
        // editor connection.
        figures.open_invoices = Some(counted_on(&ctx.handle().company_read(), &sql, None).await?);
    }
    if asked.stock_alerts {
        figures.stock_alerts = Some(counted(ctx, STOCK_ALERTS, None).await?);
    }
    Ok(figures)
}

async fn counted(ctx: &Ctx, sql: &str, since: Option<&str>) -> Result<i64> {
    counted_on(ctx.handle(), sql, since).await
}

async fn counted_on(
    handle: &xlarge_platform::db::Handle,
    sql: &str,
    since: Option<&str>,
) -> Result<i64> {
    let (open, companies) = company::bound(handle);
    let mut query = handle
        .conn()
        .query(sql)
        .bind(("xl_open", open))
        .bind(("xl_companies", companies));
    if let Some(since) = since {
        query = query.bind(("since", since.to_string()));
    }
    let mut found = query.await.map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row.get("n"))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::db::{Db, TenantId};
    use xlarge_platform::files::Store;
    use xlarge_platform::identity::{self, NewUser, Role};
    use xlarge_platform::tenant::{self, NewTenant};

    #[tokio::test]
    async fn a_stock_alert_is_counted_and_an_unasked_figure_is_not_read() -> Result<()> {
        let db = Db::in_memory().await?;
        tenant::create(
            &db,
            NewTenant {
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
        handle
            .conn()
            .query("CREATE notification SET code = 'stock.alert.below_reorder_point'")
            .await?
            .check()?;
        handle
            .conn()
            .query("CREATE notification SET code = 'other.note'")
            .await?
            .check()?;
        let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
        let figures = HOST
            .figures(
                &ctx,
                "2026-10-14",
                Asked {
                    sales: false,
                    collections: false,
                    open_invoices: false,
                    stock_alerts: true,
                },
            )
            .await?;
        assert_eq!(figures.stock_alerts, Some(1));
        assert_eq!(figures.sales, None);
        assert_eq!(figures.collections, None);
        assert_eq!(figures.open_invoices, None);
        Ok(())
    }

    /// The four figures the mail carries, each from this workspace's own rows
    /// in the period it was asked for. A count is never another workspace's:
    /// the handle is this one database.
    #[tokio::test]
    async fn every_figure_is_counted_from_this_workspaces_own_rows() -> Result<()> {
        let db = Db::in_memory().await?;
        tenant::create(
            &db,
            NewTenant {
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
        identity::create_user(
            &handle,
            NewUser {
                email: "owner@acme.example".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        xlarge_module_partners::migrate(&handle).await?;
        xlarge_module_uom::migrate(&handle).await?;
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_sales::migrate(&handle).await?;
        xlarge_module_invoice::migrate(&handle).await?;
        xlarge_module_stock::migrate(&handle).await?;
        handle
            .conn()
            .query(
                "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
                 CREATE partner:a SET code = 'C1', name = 'Customer One', kind = 'customer';
                 CREATE sales_order:in SET code = 'SO-IN', partner = partner:a,
                     currency = 'TRY', state = 'confirmed', confirmed_on = '2026-10-10',
                     created_by = $owner;
                 CREATE sales_order:out SET code = 'SO-OUT', partner = partner:a,
                     currency = 'TRY', state = 'confirmed', confirmed_on = '2026-09-01',
                     created_by = $owner;
                 CREATE sales_order:draft SET code = 'SO-DRAFT', partner = partner:a,
                     currency = 'TRY', state = 'draft', created_by = $owner;
                 CREATE invoice:open SET number = 'INV2026000000001', profile = 'efatura',
                     state = 'draft', kind = 'sale', partner = partner:a,
                     currency = 'TRY', places = 2, base_currency = 'TRY',
                     issued_on = '2026-10-10', written_on = '2026-10-10',
                     due_on = '2026-11-09', payment_days = 30,
                     customer_name = 'Customer One', customer_country = 'TR',
                     created_by = $owner;
                 CREATE invoice_line:open SET invoice = invoice:open, position = 1,
                     description = 'Service', qty = 1dec, unit_price = 1000dec,
                     discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
                 UPDATE invoice:open SET state = 'issued', version += 1;
                 CREATE invoice:paid SET number = 'INV2026000000002', profile = 'efatura',
                     state = 'draft', kind = 'sale', partner = partner:a,
                     currency = 'TRY', places = 2, base_currency = 'TRY',
                     issued_on = '2026-10-11', written_on = '2026-10-11',
                     due_on = '2026-11-10', payment_days = 30,
                     customer_name = 'Customer One', customer_country = 'TR',
                     created_by = $owner;
                 CREATE invoice_line:paid SET invoice = invoice:paid, position = 1,
                     description = 'Service', qty = 1dec, unit_price = 1000dec,
                     discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
                 UPDATE invoice:paid SET state = 'issued', version += 1;
                 CREATE invoice_payment:in SET invoice = invoice:paid,
                     paid_on = '2026-10-12', amount = 100.00dec, method = 'transfer',
                     created_by = $owner;
                 CREATE invoice_payment:out SET invoice = invoice:paid,
                     paid_on = '2026-09-02', amount = 200.00dec, method = 'cash',
                     created_by = $owner;
                 CREATE invoice_payment:given_back SET invoice = invoice:paid,
                     paid_on = '2026-10-13', amount = 50.00dec, method = 'card',
                     created_by = $owner;
                 CREATE invoice_refund SET payment = invoice_payment:given_back,
                     invoice = invoice:paid, amount = 50.00dec, refunded_on = '2026-10-14',
                     base_settled = 5000, base_cash = 5000, created_by = $owner;
                 CREATE notification:one SET code = 'stock.alert.below_reorder_point';
                 CREATE notification:two SET code = 'stock.alert.lot_expiring';
                 CREATE notification:other SET code = 'other.note';",
            )
            .await?
            .check()?;
        let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
        let figures = HOST
            .figures(
                &ctx,
                "2026-10-01",
                Asked {
                    sales: true,
                    collections: true,
                    open_invoices: true,
                    stock_alerts: true,
                },
            )
            .await?;
        assert_eq!(figures.sales, Some(1), "confirmed in the period, once");
        assert_eq!(
            figures.collections,
            Some(1),
            "paid in the period and not given back, once"
        );
        assert_eq!(
            figures.open_invoices,
            Some(2),
            "issued with something still owed"
        );
        assert_eq!(figures.stock_alerts, Some(2), "two stock codes, no other");
        Ok(())
    }

    /// A person in one company is not told another's sales, collections or
    /// open invoices (spec 189). The machine that sends the mail sees both.
    #[tokio::test]
    async fn a_person_is_not_told_another_companys_figures() -> Result<()> {
        let db = Db::in_memory().await?;
        tenant::create(
            &db,
            NewTenant {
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
        let ada = identity::create_user(
            &handle,
            NewUser {
                email: "ada@acme.example".into(),
                name: "Ada".into(),
                role: Role::Staff,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        handle
            .conn()
            .query("CREATE type::record('company', 'subsidiary') SET name = 'Subsidiary'")
            .await?
            .check()?;
        identity::add_company_member(&handle, "the", &ada.id).await?;
        xlarge_module_partners::migrate(&handle).await?;
        xlarge_module_uom::migrate(&handle).await?;
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_sales::migrate(&handle).await?;
        xlarge_module_invoice::migrate(&handle).await?;
        handle
            .conn()
            .query(
                "LET $ada = type::record('app_user', $ada);
                 CREATE partner:a SET code = 'C1', name = 'Customer One', kind = 'customer';
                 CREATE sales_order:mine SET code = 'SO-MINE', partner = partner:a,
                     currency = 'TRY', state = 'confirmed', confirmed_on = '2026-10-10',
                     company = company:the, created_by = $ada;
                 CREATE sales_order:theirs SET code = 'SO-THEIRS', partner = partner:a,
                     currency = 'TRY', state = 'confirmed', confirmed_on = '2026-10-10',
                     company = company:subsidiary, created_by = $ada;
                 CREATE invoice:mine SET number = 'INV2026000000001', profile = 'efatura',
                     state = 'draft', kind = 'sale', partner = partner:a,
                     currency = 'TRY', places = 2, base_currency = 'TRY',
                     issued_on = '2026-10-10', written_on = '2026-10-10',
                     due_on = '2026-11-09', payment_days = 30,
                     customer_name = 'Customer One', customer_country = 'TR',
                     company = company:the, created_by = $ada;
                 CREATE invoice_line:mine SET invoice = invoice:mine, position = 1,
                     description = 'Service', qty = 1dec, unit_price = 1000dec,
                     discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
                 UPDATE invoice:mine SET state = 'issued', version += 1;
                 CREATE invoice_payment:mine SET invoice = invoice:mine,
                     paid_on = '2026-10-12', amount = 100.00dec, method = 'transfer',
                     created_by = $ada;
                 CREATE invoice:theirs SET number = 'INV2026000000002', profile = 'efatura',
                     state = 'draft', kind = 'sale', partner = partner:a,
                     currency = 'TRY', places = 2, base_currency = 'TRY',
                     issued_on = '2026-10-11', written_on = '2026-10-11',
                     due_on = '2026-11-10', payment_days = 30,
                     customer_name = 'Customer One', customer_country = 'TR',
                     company = company:subsidiary, created_by = $ada;
                 CREATE invoice_line:theirs SET invoice = invoice:theirs, position = 1,
                     description = 'Service', qty = 1dec, unit_price = 1000dec,
                     discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
                 UPDATE invoice:theirs SET state = 'issued', version += 1;
                 CREATE invoice_payment:theirs SET invoice = invoice:theirs,
                     paid_on = '2026-10-12', amount = 100.00dec, method = 'transfer',
                     created_by = $ada;
                 CREATE notification SET role = 'manager', level = 'info',
                     code = 'stock.alert.low', company = 'the';
                 CREATE notification SET role = 'manager', level = 'info',
                     code = 'stock.alert.low', company = 'subsidiary';
                 CREATE notification SET role = 'manager', level = 'info',
                     code = 'stock.alert.low';",
            )
            .bind(("ada", ada.id.clone()))
            .await?
            .check()?;
        let machine = Ctx::system(&db, &Store::in_memory(), "acme").await?;
        let theirs = HOST
            .figures(
                &machine,
                "2026-10-01",
                Asked {
                    sales: true,
                    collections: true,
                    open_invoices: true,
                    stock_alerts: true,
                },
            )
            .await?;
        assert_eq!(theirs.sales, Some(2), "the machine sees both companies");
        assert_eq!(theirs.collections, Some(2));
        assert_eq!(theirs.open_invoices, Some(2));
        assert_eq!(theirs.stock_alerts, Some(3));
        let as_ada = machine.as_scheduled_by(&ada.id).await?;
        assert!(
            !as_ada.sees_every_company(),
            "the mail is drawn as the person"
        );
        let figures = HOST
            .figures(
                &as_ada,
                "2026-10-01",
                Asked {
                    sales: true,
                    collections: true,
                    open_invoices: true,
                    stock_alerts: true,
                },
            )
            .await?;
        assert_eq!(figures.sales, Some(1), "the other company's order");
        assert_eq!(figures.collections, Some(1), "the other company's payment");
        assert_eq!(
            figures.open_invoices,
            Some(1),
            "the other company's invoice"
        );
        assert_eq!(
            figures.stock_alerts,
            Some(2),
            "their own and the one about no company"
        );
        Ok(())
    }

    /// A return to a supplier is not an open customer invoice in the digest.
    #[tokio::test]
    async fn a_supplier_return_is_not_counted_as_an_open_invoice() -> Result<()> {
        let db = Db::in_memory().await?;
        tenant::create(
            &db,
            NewTenant {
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
        identity::create_user(
            &handle,
            NewUser {
                email: "owner@acme.example".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        xlarge_module_partners::migrate(&handle).await?;
        xlarge_module_uom::migrate(&handle).await?;
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_sales::migrate(&handle).await?;
        xlarge_module_invoice::migrate(&handle).await?;
        handle
            .conn()
            .query(
                "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
                 CREATE partner:c SET code = 'C1', name = 'Customer One', kind = 'customer';
                 CREATE partner:s SET code = 'S1', name = 'Supplier One', kind = 'supplier';
                 CREATE invoice:sale SET number = 'INV2026000000001', profile = 'efatura',
                     state = 'draft', kind = 'sale', partner = partner:c,
                     currency = 'TRY', places = 2, base_currency = 'TRY',
                     issued_on = '2026-10-10', written_on = '2026-10-10',
                     due_on = '2026-11-09', payment_days = 30,
                     customer_name = 'Customer One', customer_country = 'TR',
                     created_by = $owner;
                 CREATE invoice_line:sale SET invoice = invoice:sale, position = 1,
                     description = 'Service', qty = 1dec, unit_price = 1000dec,
                     discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
                 UPDATE invoice:sale SET state = 'issued', version += 1;
                 CREATE invoice:ret SET number = 'INV2026000000002', profile = 'efatura',
                     state = 'draft', kind = 'return',
                     refers_to_number = 'SUP2026000000001', refers_to_date = '2026-10-01',
                     partner = partner:s, currency = 'TRY', places = 2, base_currency = 'TRY',
                     issued_on = '2026-10-11', written_on = '2026-10-11',
                     due_on = '2026-10-11', payment_days = 0,
                     customer_name = 'Supplier One', customer_country = 'TR',
                     created_by = $owner;
                 CREATE invoice_line:ret SET invoice = invoice:ret, position = 1,
                     description = 'Returned stock', qty = 1dec, unit_price = 500dec,
                     discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
                 UPDATE invoice:ret SET sealed = true, version += 1;
                 UPDATE invoice:ret SET state = 'issued', version += 1;",
            )
            .await?
            .check()?;
        let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
        let figures = HOST
            .figures(
                &ctx,
                "2026-10-01",
                Asked {
                    sales: false,
                    collections: false,
                    open_invoices: true,
                    stock_alerts: false,
                },
            )
            .await?;
        assert_eq!(
            figures.open_invoices,
            Some(1),
            "only the customer sale counts as an open invoice"
        );
        Ok(())
    }
}
