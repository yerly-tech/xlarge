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
    crate::filing::seller(&ctx).await?;
    crate::filing::untaxed(&ctx, &customer.id).await?;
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

/// A customer who receives e-invoices, opted in, with no district on the card:
/// how every one of them is right after the upgrade that added the field.
async fn no_district(world: &World) -> Result<String> {
    let partner = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "name": "Ege Lab", "kind": "customer", "taxNumber": "1111111114",
            "address": "Kordon 2", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?;
    xlarge_module_invoice::identity::set_partner_fiscal(
        &world.ctx,
        serde_json::from_value(serde_json::json!({
            "id": partner.id, "version": 0, "eInvoice": true,
        }))
        .expect("a change"),
    )
    .await?;
    opt_in(world, &partner.id).await?;
    Ok(partner.id)
}

async fn opt_in(world: &World, partner: &str) -> Result<()> {
    let now = xlarge_module_partners::actions::get(&world.handle, partner).await?;
    xlarge_module_partners::actions::set_auto_post(&world.handle, partner, now.version, true)
        .await
        .map(|_| ())
}

/// The seller with everything an e-invoice names.
async fn whole_seller(world: &World) -> Result<()> {
    xlarge_module_invoice::identity::set(
        &world.ctx,
        serde_json::from_value(serde_json::json!({
            "legalName": "Acme Lab", "taxNumber": "1234567890", "taxOffice": "Kozyatagi",
            "address": "Ataturk Cad. 12", "city": "Istanbul", "district": "Kadikoy",
        }))
        .expect("an identity"),
    )
    .await
    .map(|_| ())
}

async fn taxed_for(world: &World, partner: &str) -> Result<xlarge_module_invoice::model::Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: partner.into(),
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
            unit_price: d("10"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    invoices::get(&world.handle, &draft.row.id).await
}

/// Opted in before the upgrade, when nobody was asked for a district.
async fn opted_in_before(world: &World, id: &str) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('invoice', $id) SET
                 auto_post = 'at_date', post_on = '2026-09-30', version += 1",
        )
        .bind(("id", id.to_string()))
        .await?
        .check()?;
    Ok(())
}

#[tokio::test]
async fn a_refused_draft_is_left_with_its_reason_and_the_rest_are_posted() -> Result<()> {
    let world = ready().await?;
    xlarge_module_invoice::seed(&world.handle).await?;
    whole_seller(&world).await?;
    let lacking = no_district(&world).await?;
    let stuck = taxed_for(&world, &lacking).await?;
    opted_in_before(&world, &stuck.row.id).await?;
    opt_in(&world, &world.customer).await?;
    let fine = taxed_for(&world, &world.customer).await?;
    opted_in_before(&world, &fine.row.id).await?;

    assert_eq!(invoices::autopost_due(&world.ctx).await?, 1);
    let posted = invoices::get(&world.handle, &fine.row.id).await?;
    assert_eq!(posted.row.state, "issued");
    let left = invoices::get(&world.handle, &stuck.row.id).await?;
    assert_eq!(left.row.state, "draft");
    assert_eq!(left.row.number, None);
    assert_eq!(
        left.row.post_refused.as_deref(),
        Some("invoice.file_needs_district")
    );
    let named = left.row.post_refused_params.as_ref().expect("whose");
    assert_eq!(named["partner"], "Ege Lab");
    // The managers' bell says it too: nobody was at the screen.
    xlarge_platform::entitlement::grant(&world.db, "acme", "invoice", None, None).await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let ran = xlarge_platform::notify::evaluate(&machine).await?;
    assert_eq!(ran.broken, 0, "every rule ran");
    let mut rung = world
        .handle
        .conn()
        .query("SELECT VALUE params.customer FROM notification WHERE code = 'invoice.alert.post_refused'")
        .await?;
    let rung: Vec<String> = rung.take(0)?;
    assert_eq!(rung, ["Ege Lab"]);

    // A second day with the same answer writes nothing on the draft.
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 0);
    let again = invoices::get(&world.handle, &stuck.row.id).await?;
    assert_eq!(again.row.version, left.row.version);

    // The card is filled in, and the next run issues it.
    let card = xlarge_module_partners::actions::get(&world.handle, &lacking).await?;
    xlarge_module_partners::actions::update(
        &world.handle,
        &lacking,
        serde_json::from_value(serde_json::json!({
            "version": card.version, "district": "Konak",
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 1);
    let issued = invoices::get(&world.handle, &stuck.row.id).await?;
    assert_eq!(issued.row.state, "issued");
    assert_eq!(issued.row.post_refused, None);
    assert_eq!(issued.row.post_refused_params, None);
    Ok(())
}

/// A failure that is not about the draft is not written on it.
#[tokio::test]
async fn a_database_that_fails_stops_the_run() -> Result<()> {
    let world = ready().await?;
    opt_in(&world, &world.customer).await?;
    let draft = open_draft(&world).await?;
    opted_in_before(&world, &draft.row.id).await?;
    world
        .handle
        .conn()
        .query("REMOVE TABLE invoice_identity")
        .await?
        .check()?;
    let err = invoices::autopost_due(&world.ctx)
        .await
        .expect_err("no table to read");
    assert_eq!(err.status, 500, "{err:?}");
    let now = invoices::get(&world.handle, &draft.row.id).await?;
    assert_eq!(now.row.post_refused, None);
    Ok(())
}

#[tokio::test]
async fn switching_automatic_posting_on_says_what_the_partner_lacks() -> Result<()> {
    let world = ready().await?;
    let lacking = no_district(&world).await?;
    let draft = taxed_for(&world, &lacking).await?;
    let choose = |mode: &str, version| {
        invoices::set_autopost(
            &world.ctx,
            Autopost {
                id: draft.row.id.clone(),
                version,
                auto_post: mode.into(),
                post_on: Some("2026-10-15".into()),
            },
        )
    };
    let err = choose("at_date", draft.row.version)
        .await
        .expect_err("no district");
    assert_eq!(err.code, "invoice.file_needs_district");
    assert_eq!(err.params["partner"], "Ege Lab");
    assert_eq!(err.field.as_deref(), Some("district"));
    // Off asks for nothing.
    choose("no", draft.row.version).await?;

    // The partner's own switch asks the same, through the port partners owns.
    let err = xlarge_module_invoice::needs::card(&world.handle, &lacking)
        .await
        .expect_err("no district");
    assert_eq!(err.code, "invoice.file_needs_district");
    // An e-Archive customer is asked for nothing.
    xlarge_module_invoice::needs::card(&world.handle, &world.customer).await?;
    Ok(())
}
