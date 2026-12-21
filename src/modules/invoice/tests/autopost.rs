//! A draft with a future day posts on that day when the partner opted in
//! too. A late job still dates the invoice on the chosen day (spec 196).

use rust_decimal::Decimal;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Autopost, Issuing, NewInvoice, NewLine};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

mod issue_day;

struct World {
    db: Db,
    handle: Handle,
    ctx: Ctx,
    customer: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    ready_in(None, "2026-09-30T09:00:00Z").await
}

async fn ready_in(timezone: Option<String>, now: &str) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed(now).expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone,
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
    identity::create_user(
        &handle,
        NewUser {
            email: "manager@example.com".into(),
            name: "Manager".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?;
    Ok(World {
        db,
        handle,
        ctx,
        customer: customer.id,
    })
}

async fn open_draft(world: &World) -> Result<xlarge_module_invoice::model::Invoice> {
    draft(world, None).await
}

async fn draft(
    world: &World,
    payment_days: Option<i64>,
) -> Result<xlarge_module_invoice::model::Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days,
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
            unit_price: d("10"),
            discount: None,
            vat_code: "KDV0".into(),
            withholding_code: None,
        },
    )
    .await?;
    invoices::get(&world.handle, &draft.row.id).await
}

#[tokio::test]
async fn a_future_draft_posts_on_its_day_when_both_opt_in() -> Result<()> {
    let world = ready().await?;
    let draft = open_draft(&world).await?;
    assert_eq!(draft.row.auto_post, "no");
    let opted = invoices::set_autopost(
        &world.ctx,
        Autopost {
            id: draft.row.id.clone(),
            version: draft.row.version,
            auto_post: "at_date".into(),
            post_on: Some("2026-10-15".into()),
        },
    )
    .await?;
    assert_eq!(opted.row.post_on.as_deref(), Some("2026-10-15"));
    // The partner has not opted in, and the day has not arrived.
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 0);

    let partner = xlarge_module_partners::actions::get(&world.handle, &world.customer).await?;
    xlarge_module_partners::actions::set_auto_post(
        &world.handle,
        &partner.id,
        partner.version,
        true,
    )
    .await?;
    assert_eq!(
        invoices::autopost_due(&world.ctx).await?,
        0,
        "the day is ahead"
    );

    world
        .db
        .set_clock(Clock::fixed("2026-10-20T09:00:00Z").expect("a later day"));
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 1);
    let issued = invoices::get(&world.handle, &draft.row.id).await?;
    assert_eq!(issued.row.state, "issued");
    assert_eq!(issued.row.issued_on.as_deref(), Some("2026-10-15"));
    let number = issued.row.number.expect("a number");
    assert!(number.contains("2026"), "{number}");
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 0);

    // The document itself stayed off, so the partner's flag is not enough.
    let other = open_draft(&world).await?;
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 0);
    assert_eq!(
        invoices::get(&world.handle, &other.row.id).await?.row.state,
        "draft"
    );
    // A person can still issue by hand, without either flag.
    let by_hand = invoices::issue(
        &world.ctx,
        Issuing {
            id: other.row.id.clone(),
            version: other.row.version,
            rate: None,
        },
    )
    .await?;
    assert_eq!(by_hand.row.state, "issued");
    Ok(())
}
