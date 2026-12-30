//! Dealers (spec 086): every rule with a test that tries to break it.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_dealers::model::{
    BrandChange, Claim, DealerChange, NewDealer, NewOrder, Opening, OrderLine, TierChange,
};
use xlarge_module_dealers::{cards, directory, links, orders};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

pub(super) struct World {
    pub(super) db: Db,
    pub(super) handle: Handle,
    pub(super) owner: Ctx,
    machine: Ctx,
    pub(super) partner: String,
}

pub(super) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

pub(super) async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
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
    xlarge_module_dealers::migrate(&handle).await?;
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
    let files = Store::in_memory();
    let owner = Ctx::open(&db, &files, "acme", &grant.token).await?;
    let machine = Ctx::system(&db, &files, "acme").await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Aegean Supply", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    for (sku, name) in [("PAPER", "Filter paper"), ("TUBE", "Test tube")] {
        xlarge_module_products::actions::create(
            &handle,
            serde_json::from_value(json!({ "sku": sku, "name": name, "unit": "PCS" }))
                .expect("a product"),
        )
        .await?;
    }
    Ok(World {
        db,
        handle,
        owner,
        machine,
        partner,
    })
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

pub(super) async fn a_dealer(world: &World, limit: Option<&str>) -> Result<String> {
    Ok(cards::mark(
        &world.owner,
        NewDealer {
            partner: world.partner.clone(),
            tier: Some("gold".into()),
            territory: Some("Ege".into()),
            credit_limit: limit.map(d),
            note: None,
            listed: false,
        },
    )
    .await?
    .id)
}

#[tokio::test]
async fn an_order_whose_sales_order_cannot_be_seen_still_holds_credit() -> Result<()> {
    let world = ready().await?;
    let dealer = a_dealer(&world, None).await?;
    world
        .handle
        .guarded(
            "CREATE dealer_order SET dealer = type::record('dealer', $dealer),
             link = dealer_link:missing, amount = 10dec, currency = 'TRY',
             ordered = [], sales_order = 'missing';",
        )
        .bind("dealer", dealer.clone())
        .run()
        .await?;
    orders::release(&world.owner, &dealer).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE state FROM dealer_order WHERE dealer = type::record('dealer', $dealer)",
        )
        .bind(("dealer", dealer.clone()))
        .await
        .map_err(AppError::from)?;
    let states: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(states, ["held"]);
    Ok(())
}

#[tokio::test]
async fn a_partner_is_a_dealer_once_with_a_tier_of_four_and_its_maker_kept() -> Result<()> {
    let world = ready().await?;
    // invariant 191: no tier chosen is standard.
    let card = cards::mark(
        &world.owner,
        NewDealer {
            partner: world.partner.clone(),
            tier: None,
            territory: None,
            credit_limit: None,
            note: None,
            listed: false,
        },
    )
    .await?;
    assert_eq!(card.tier, "standard");
    assert_eq!(card.name, "Aegean Supply");
    // invariant 182: who made it is kept.
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(created_by) FROM type::record('dealer', $id)")
        .bind(("id", card.id.clone()))
        .await
        .map_err(AppError::from)?;
    let by: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(by, [world.owner.principal().user.clone()]);
    // invariant 189: a second card for one partner is refused.
    let twice = cards::mark(
        &world.owner,
        NewDealer {
            partner: world.partner.clone(),
            tier: None,
            territory: None,
            credit_limit: None,
            note: None,
            listed: false,
        },
    )
    .await
    .expect_err("one card");
    assert_eq!(code(&twice), "dealers.already_a_dealer");
    // invariant 190: a tier that is not one of four is refused, by the action
    // and by the schema.
    let wrong = serde_json::from_value::<DealerChange>(json!({
        "id": card.id, "version": card.version, "tier": "diamond"
    }))
    .expect("a change");
    assert_eq!(
        code(
            &cards::update(&world.handle, wrong)
                .await
                .expect_err("no diamond")
        ),
        "dealers.no_such_tier"
    );
    let raw = world
        .handle
        .conn()
        .query("UPDATE type::record('dealer', $id) SET tier = 'diamond', version = version + 1")
        .bind(("id", card.id.clone()))
        .await
        .and_then(|response| response.check());
    assert!(raw.is_err(), "the schema refuses a fifth tier");
    // invariant 183: the partner is fixed once made; a change cannot name it.
    assert!(
        serde_json::from_value::<DealerChange>(json!({
            "id": card.id, "version": card.version, "partner": "another"
        }))
        .is_err(),
        "a change has no partner"
    );
    let moved = world
        .handle
        .conn()
        .query("UPDATE type::record('dealer', $id) SET partner = partner:another, version = version + 1")
        .bind(("id", card.id.clone()))
        .await
        .and_then(|response| response.check());
    assert!(moved.is_err(), "the partner is read-only");
    // invariant 185: a partner this workspace does not have is refused.
    let stranger = cards::mark(
        &world.owner,
        NewDealer {
            partner: "nobody".into(),
            tier: None,
            territory: None,
            credit_limit: None,
            note: None,
            listed: false,
        },
    )
    .await
    .expect_err("no such partner");
    assert_eq!(code(&stranger), "dealers.no_such_partner");
    // invariant 192: archived and restored, the card kept.
    let archived = cards::set_active(&world.handle, &card.id, card.version, false).await?;
    assert!(!archived.active);
    let back = cards::set_active(&world.handle, &card.id, archived.version, true).await?;
    assert!(back.active);
    assert_eq!(back.tier, "standard");
    Ok(())
}

#[tokio::test]
async fn a_dealer_pays_the_catalog_price_less_its_tier_and_a_closed_product_is_not_sold()
-> Result<()> {
    let world = ready().await?;
    let dealer = a_dealer(&world, None).await?;
    let opened = cards::open(
        &world.owner,
        Opening {
            product: "PAPER".into(),
            price: d("100.00"),
            vat: "KDV20".into(),
            version: 0,
        },
    )
    .await?;
    assert_eq!(opened.price, d("100.00"));
    cards::set_tier(
        &world.handle,
        TierChange {
            id: "gold".into(),
            discount: d("10"),
            version: 0,
        },
    )
    .await?;
    assert_eq!(cards::discount_of(&world.handle, "gold").await?, d("10"));
    assert_eq!(cards::for_tier(d("100.00"), d("10"), 2), d("90.00"));
    assert_eq!(cards::for_tier(d("33.33"), d("12.5"), 2), d("29.16"));
    let refused = cards::set_tier(
        &world.handle,
        TierChange {
            id: "gold".into(),
            discount: d("101"),
            version: 0,
        },
    )
    .await
    .expect_err("over a hundred");
    assert_eq!(code(&refused), "dealers.discount_out_of_range");

    let (invitation, caller, dealer_ctx) = linked(&world, &dealer).await?;
    let _ = invitation;
    let held = orders::place(
        &dealer_ctx,
        &caller,
        NewOrder {
            lines: vec![OrderLine {
                sku: "PAPER".into(),
                qty: d("3"),
            }],
            note: None,
            reference: Some("PO-7".into()),
        },
    )
    .await?;
    // invariant 369: the line is at the server's price, 90.00, and the order
    // comes to 3 × 90 with 20 % VAT.
    assert_eq!(held.lines[0].price, d("90.00"));
    assert_eq!(held.amount, d("324.00"));
    assert!(
        serde_json::from_value::<NewOrder>(json!({
            "lines": [{ "sku": "PAPER", "qty": "1", "price": "1" }]
        }))
        .is_err(),
        "a line carries no price"
    );
    // invariant 363: a product not in the catalog, or nobody's, is refused.
    for sku in ["TUBE", "NOBODY"] {
        let refused = orders::place(
            &dealer_ctx,
            &caller,
            NewOrder {
                lines: vec![OrderLine {
                    sku: sku.into(),
                    qty: d("1"),
                }],
                note: None,
                reference: None,
            },
        )
        .await
        .expect_err("not in the catalog");
        assert_eq!(code(&refused), "dealers.not_in_catalog");
    }
    // invariant 355: a closed product is out of the catalog and of new
    // orders, its price kept for when it opens again.
    let row = cards::price(&world.handle, &opened.id).await?;
    cards::set_open(&world.handle, &row.id, row.version, false).await?;
    let page = cards::open_catalog(&world.handle, Default::default()).await?;
    assert!(
        page.rows.is_empty(),
        "closed is out of the dealers' catalog"
    );
    let refused = orders::place(
        &dealer_ctx,
        &caller,
        NewOrder {
            lines: vec![OrderLine {
                sku: "PAPER".into(),
                qty: d("1"),
            }],
            note: None,
            reference: None,
        },
    )
    .await
    .expect_err("closed");
    assert_eq!(code(&refused), "dealers.not_in_catalog");
    let row = cards::price(&world.handle, &opened.id).await?;
    let reopened = cards::set_open(&world.handle, &row.id, row.version, true).await?;
    assert_eq!(reopened.price, d("100.00"));
    Ok(())
}

/// A dealer invited and claimed: its invitation, its caller and the machine
/// acting for its link.
pub(super) async fn linked(
    world: &World,
    dealer: &str,
) -> Result<(String, xlarge_module_dealers::model::Caller, Ctx)> {
    let now = world.db.clock().now();
    let invitation = links::invite(&world.owner, dealer, now).await?;
    let claimed = links::claim(
        &world.machine,
        Claim {
            secret: invitation.secret.clone(),
            business_id: "01J9Z3K5Q8R2T4V6W8X0Y2Z4A6".into(),
            business_name: "Ege Kafe".into(),
        },
        now,
    )
    .await?;
    let caller = links::caller(&world.handle, &claimed.secret)
        .await?
        .expect("the key names its link");
    let ctx = world.machine.acting_for("dealer", &caller.link)?;
    Ok((invitation.secret, caller, ctx))
}

#[tokio::test]
async fn a_code_is_claimed_once_within_its_hours_and_a_key_names_only_a_live_link() -> Result<()> {
    let world = ready().await?;
    let dealer = a_dealer(&world, None).await?;
    let now = world.db.clock().now();

    // An expired code.
    let old = links::invite(&world.owner, &dealer, now).await?;
    let late = links::claim(
        &world.machine,
        Claim {
            secret: old.secret.clone(),
            business_id: "biz-1".into(),
            business_name: "Ege Kafe".into(),
        },
        now + chrono::Duration::hours(73),
    )
    .await
    .expect_err("past its hours");
    assert_eq!(code(&late), "dealers.code_expired");
    // A new invitation replaces the pending one's code.
    let invitation = links::invite(&world.owner, &dealer, now).await?;
    let replaced = links::claim(
        &world.machine,
        Claim {
            secret: old.secret,
            business_id: "biz-1".into(),
            business_name: "Ege Kafe".into(),
        },
        now,
    )
    .await
    .expect_err("replaced");
    assert_eq!(code(&replaced), "dealers.no_such_code");
    // invariant 865: a pending link has no key, so nothing resolves yet.
    let mut response = world
        .handle
        .conn()
        .query("RETURN count(SELECT id FROM dealer_key)")
        .await
        .map_err(AppError::from)?;
    let keys: Option<i64> = response.take(0).map_err(AppError::from)?;
    assert_eq!(keys, Some(0));
    // Only the machine claims.
    let posing = links::claim(
        &world.owner,
        Claim {
            secret: invitation.secret.clone(),
            business_id: "biz-1".into(),
            business_name: "Ege Kafe".into(),
        },
        now,
    )
    .await
    .expect_err("the door's");
    assert_eq!(code(&posing), "dealers.door_only");

    let claimed = links::claim(
        &world.machine,
        Claim {
            secret: invitation.secret.to_lowercase(),
            business_id: "biz-1".into(),
            business_name: "Ege Kafe".into(),
        },
        now,
    )
    .await?;
    assert!(claimed.secret.starts_with("xld_"));
    // invariant 856: the key names its own link and dealer, nothing the
    // caller says.
    let caller = links::caller(&world.handle, &claimed.secret)
        .await?
        .expect("a caller");
    assert_eq!(caller.dealer, dealer);
    assert_eq!(caller.tier, "gold");
    assert!(links::caller(&world.handle, "xld_nothing").await?.is_none());
    // invariant 864: the code is spent.
    let again = links::claim(
        &world.machine,
        Claim {
            secret: invitation.secret.clone(),
            business_id: "biz-2".into(),
            business_name: "Another".into(),
        },
        now,
    )
    .await
    .expect_err("once");
    assert_eq!(code(&again), "dealers.no_such_code");
    // invariant 863: an active link refuses a new invitation.
    let refused = links::invite(&world.owner, &dealer, now)
        .await
        .expect_err("linked");
    assert_eq!(code(&refused), "dealers.already_linked");
    // invariant 855: an archived dealer's key names nobody.
    let card = cards::get(&world.handle, &dealer).await?;
    let archived = cards::set_active(&world.handle, &dealer, card.version, false).await?;
    assert!(
        links::caller(&world.handle, &claimed.secret)
            .await?
            .is_none()
    );
    cards::set_active(&world.handle, &dealer, archived.version, true).await?;
    assert!(
        links::caller(&world.handle, &claimed.secret)
            .await?
            .is_some()
    );
    // invariant 862: a revoked key names nobody at once.
    links::revoke(&world.owner, &dealer, now).await?;
    assert!(
        links::caller(&world.handle, &claimed.secret)
            .await?
            .is_none()
    );
    // And the business may be linked again by a new invitation.
    let fresh = links::invite(&world.owner, &dealer, now).await?;
    links::claim(
        &world.machine,
        Claim {
            secret: fresh.secret,
            business_id: "biz-1".into(),
            business_name: "Ege Kafe".into(),
        },
        now,
    )
    .await?;
    Ok(())
}

/// A second invitation that both passed the pending check leaves a code.
/// Claiming spends every code of that link, not only the one that was typed.
#[tokio::test]
async fn a_claim_spends_every_code_of_the_link() -> Result<()> {
    let world = ready().await?;
    let dealer = a_dealer(&world, None).await?;
    let now = world.db.clock().now();
    let invitation = links::invite(&world.owner, &dealer, now).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('dealer_code', 'leftover') SET
                 link = type::record('dealer_link', $dealer),
                 until = <datetime>$until",
        )
        .bind(("dealer", dealer.clone()))
        .bind(("until", now + chrono::Duration::hours(72)))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    links::claim(
        &world.machine,
        Claim {
            secret: invitation.secret,
            business_id: "01J9Z3K5Q8R2T4V6W8X0Y2Z4A6".into(),
            business_name: "Ege Kafe".into(),
        },
        now,
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "RETURN count(SELECT id FROM dealer_code
                 WHERE link = type::record('dealer_link', $dealer))",
        )
        .bind(("dealer", dealer))
        .await
        .map_err(AppError::from)?;
    let left: Option<i64> = response.take(0).map_err(AppError::from)?;
    assert_eq!(left, Some(0), "a leftover code of a claimed link is gone");
    Ok(())
}

#[tokio::test]
async fn an_order_past_the_credit_limit_is_refused_with_what_is_left() -> Result<()> {
    let world = ready().await?;
    let dealer = a_dealer(&world, Some("1000.00")).await?;
    cards::open(
        &world.owner,
        Opening {
            product: "PAPER".into(),
            price: d("100.00"),
            vat: "KDV20".into(),
            version: 0,
        },
    )
    .await?;
    let (_, caller, ctx) = linked(&world, &dealer).await?;
    let order = |qty: &str| NewOrder {
        lines: vec![OrderLine {
            sku: "PAPER".into(),
            qty: d(qty),
        }],
        note: None,
        reference: None,
    };
    // 7 × 100 × 1.2 = 840 held.
    orders::place(&ctx, &caller, order("7")).await?;
    let refused = orders::place(&ctx, &caller, order("2"))
        .await
        .expect_err("past the limit");
    assert_eq!(code(&refused), "dealers.over_credit");
    let left = refused.params.get("left").map(|left| d(left));
    assert_eq!(left, Some(d("160")), "{refused:?}");
    // 1 × 120 fits what is left.
    orders::place(&ctx, &caller, order("1")).await?;
    let (owed, currency) = orders::owed(&world.owner, &dealer).await?;
    assert_eq!((owed, currency.as_str()), (d("960.00"), "TRY"));
    // Only the door orders.
    let posing = orders::place(&world.owner, &caller, order("1"))
        .await
        .expect_err("the door's");
    assert_eq!(code(&posing), "dealers.door_only");
    Ok(())
}

/// `failed` is how the door lets go of a hold when no sales order was made.
/// A miss — the wrong order, or one that already moved — has to be a code,
/// or the door treats the hold as cleared.
#[tokio::test]
async fn failing_an_order_that_did_not_move_returns_a_code() -> Result<()> {
    let world = ready().await?;
    let dealer = a_dealer(&world, None).await?;
    cards::open(
        &world.owner,
        Opening {
            product: "PAPER".into(),
            price: d("100.00"),
            vat: "KDV20".into(),
            version: 0,
        },
    )
    .await?;
    let (_, caller, ctx) = linked(&world, &dealer).await?;
    let held = orders::place(
        &ctx,
        &caller,
        NewOrder {
            lines: vec![OrderLine {
                sku: "PAPER".into(),
                qty: d("1"),
            }],
            note: None,
            reference: None,
        },
    )
    .await?;
    orders::failed(&ctx, &caller, &held.id).await?;
    let again = orders::failed(&ctx, &caller, &held.id)
        .await
        .expect_err("already failed");
    assert_eq!(code(&again), "dealers.no_such_order");
    let missing = orders::failed(&ctx, &caller, "nobody")
        .await
        .expect_err("no row");
    assert_eq!(code(&missing), "dealers.no_such_order");
    let row = orders::one(&world.handle, &caller.link, &held.id)
        .await?
        .expect("the order stays");
    assert_eq!(row.state, "failed");
    Ok(())
}

/// A tier's discount and a second opening of a product move only at the
/// version the caller read. Two writers who both saw the old row do not both land.
#[tokio::test]
async fn a_tier_and_a_second_opening_refuse_a_stale_version() -> Result<()> {
    let world = ready().await?;
    let first = cards::set_tier(
        &world.handle,
        TierChange {
            id: "gold".into(),
            discount: d("10"),
            version: 0,
        },
    )
    .await?;
    let gold = first.iter().find(|tier| tier.id == "gold").expect("gold");
    assert_eq!(gold.version, 1);
    let stale_tier = cards::set_tier(
        &world.handle,
        TierChange {
            id: "gold".into(),
            discount: d("12"),
            version: 0,
        },
    )
    .await
    .expect_err("the tier moved");
    assert_eq!(code(&stale_tier), "dealers.stale");
    assert_eq!(cards::discount_of(&world.handle, "gold").await?, d("10"));

    let opened = cards::open(
        &world.owner,
        Opening {
            product: "PAPER".into(),
            price: d("100.00"),
            vat: "KDV20".into(),
            version: 0,
        },
    )
    .await?;
    assert_eq!(opened.version, 1);
    let stale_price = cards::open(
        &world.owner,
        Opening {
            product: "PAPER".into(),
            price: d("80.00"),
            vat: "KDV20".into(),
            version: 0,
        },
    )
    .await
    .expect_err("the price moved");
    assert_eq!(code(&stale_price), "dealers.stale");
    assert_eq!(
        cards::price(&world.handle, &opened.id).await?.price,
        d("100.00")
    );
    let changed = cards::open(
        &world.owner,
        Opening {
            product: "PAPER".into(),
            price: d("80.00"),
            vat: "KDV20".into(),
            version: opened.version,
        },
    )
    .await?;
    assert_eq!(changed.price, d("80.00"));
    assert_eq!(changed.version, 2);
    Ok(())
}

/// A catalog price is kept at the currency's places, and an order whose VAT
/// code tax no longer knows is refused rather than charged at nothing.
#[tokio::test]
async fn a_catalog_price_is_rounded_and_a_missing_vat_is_refused() -> Result<()> {
    let world = ready().await?;
    let opened = cards::open(
        &world.owner,
        Opening {
            product: "TUBE".into(),
            price: d("10.555"),
            vat: "KDV20".into(),
            version: 0,
        },
    )
    .await?;
    assert_eq!(opened.price, d("10.56"));
    let changed = cards::change_price(
        &world.owner,
        xlarge_module_dealers::model::PriceChange {
            id: opened.id.clone(),
            version: opened.version,
            price: Some(d("3.335")),
            vat: None,
        },
    )
    .await?;
    assert_eq!(changed.price, d("3.34"));

    world
        .handle
        .conn()
        .query("UPDATE type::record('dealer_price', $id) SET vat = 'GONE', version = version + 1")
        .bind(("id", opened.id.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let dealer = a_dealer(&world, None).await?;
    let (_, caller, ctx) = linked(&world, &dealer).await?;
    let refused = orders::place(
        &ctx,
        &caller,
        NewOrder {
            lines: vec![OrderLine {
                sku: "TUBE".into(),
                qty: d("1"),
            }],
            note: None,
            reference: None,
        },
    )
    .await
    .expect_err("the rate is gone");
    assert_eq!(code(&refused), "dealers.no_such_vat");
    Ok(())
}

#[tokio::test]
async fn the_brand_page_is_written_at_its_version() -> Result<()> {
    let world = ready().await?;
    let first = cards::set_brand(
        &world.handle,
        BrandChange {
            version: 0,
            text: Some(Some("Paper and glass since 1998.".into())),
        },
    )
    .await?;
    assert_eq!(first.version, 1);
    // invariant 857: the brand's name is the workspace's own.
    let page = cards::brand_page(&world.machine).await?;
    assert_eq!(page.name, "Acme");
    assert_eq!(page.text.as_deref(), Some("Paper and glass since 1998."));
    let stale = cards::set_brand(
        &world.handle,
        BrandChange {
            version: 0,
            text: Some(None),
        },
    )
    .await
    .expect_err("stale");
    assert_eq!(code(&stale), "dealers.stale");
    Ok(())
}

#[tokio::test]
async fn a_listed_dealer_is_on_the_city_list_and_its_page_shows_the_tier() -> Result<()> {
    let world = ready().await?;
    let kadikoy = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Pier Supply",
            "kind": "customer",
            "city": "Kadikoy",
        }))
        .expect("a partner"),
    )
    .await?;
    let besiktas = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Hill Supply <script>",
            "kind": "customer",
            "city": "Besiktas",
        }))
        .expect("a partner"),
    )
    .await?;
    let quiet = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Quiet Supply",
            "kind": "customer",
            "city": "Kadikoy",
        }))
        .expect("a partner"),
    )
    .await?;
    let pier = cards::mark(
        &world.owner,
        NewDealer {
            partner: kadikoy.id.clone(),
            tier: Some("gold".into()),
            territory: Some("Ege".into()),
            credit_limit: Some(d("5000")),
            note: Some("internal".into()),
            listed: true,
        },
    )
    .await?;
    assert!(pier.listed);
    let hill = cards::mark(
        &world.owner,
        NewDealer {
            partner: besiktas.id.clone(),
            tier: Some("silver".into()),
            territory: None,
            credit_limit: None,
            note: None,
            listed: false,
        },
    )
    .await?;
    assert!(!hill.listed);
    cards::mark(
        &world.owner,
        NewDealer {
            partner: quiet.id.clone(),
            tier: Some("platinum".into()),
            territory: None,
            credit_limit: None,
            note: None,
            listed: true,
        },
    )
    .await?;
    let all = directory::list(&world.handle, "").await?;
    let names: Vec<&str> = all.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["Pier Supply", "Quiet Supply"]);
    let city = directory::list(&world.handle, " kadikoy ").await?;
    assert_eq!(city.len(), 2);
    let one_city = directory::list(&world.handle, "Besiktas").await?;
    assert!(one_city.is_empty(), "an unlisted dealer is not in its city");
    let page = directory::one(&world.handle, &pier.id).await?;
    assert_eq!(page.tier, "gold");
    assert_eq!(page.city.as_deref(), Some("Kadikoy"));
    let wire = serde_json::to_value(&page).expect("json");
    assert!(wire.get("creditLimit").is_none());
    assert!(wire.get("note").is_none());
    assert!(wire.get("territory").is_none());
    let hidden = directory::one(&world.handle, &hill.id).await;
    assert_eq!(code(&hidden.expect_err("not listed")), "dealers.not_found");
    let listed = cards::update(
        &world.handle,
        serde_json::from_value(json!({
            "id": hill.id,
            "version": hill.version,
            "listed": true,
        }))
        .expect("a change"),
    )
    .await?;
    assert!(listed.listed);
    let shown = directory::one(&world.handle, &hill.id).await?;
    assert_eq!(shown.tier, "silver");
    assert_eq!(shown.city.as_deref(), Some("Besiktas"));
    let archived = cards::set_active(&world.handle, &hill.id, listed.version, false).await?;
    assert!(
        directory::one(&world.handle, &archived.id).await.is_err(),
        "an archived dealer leaves the list"
    );
    xlarge_module_partners::actions::archive(&world.handle, &quiet.id, quiet.version).await?;
    let left = directory::list(&world.handle, "Kadikoy").await?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "Pier Supply");
    Ok(())
}

/// A dealer's credit hold is released as soon as its sales order has an issued
/// invoice, however many newer invoices for that dealer came after it.
#[tokio::test]
async fn a_dealers_hold_is_released_however_many_invoices_came_after() -> Result<()> {
    let world = ready().await?;
    xlarge_module_invoice::migrate(&world.handle).await?;
    xlarge_module_invoice::extend(&world.handle).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "invoice", None, None).await?;
    let files = Store::in_memory();
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &files, "acme", &grant.token).await?;
    let machine = Ctx::system(&world.db, &files, "acme").await?;
    xlarge_module_invoice::identity::set(
        &owner,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;

    let dealer = cards::mark(
        &owner,
        NewDealer {
            partner: world.partner.clone(),
            tier: Some("gold".into()),
            territory: Some("Ege".into()),
            credit_limit: Some(d("1000.00")),
            note: None,
            listed: false,
        },
    )
    .await?
    .id;
    cards::open(
        &owner,
        Opening {
            product: "PAPER".into(),
            price: d("100.00"),
            vat: "KDV20".into(),
            version: 0,
        },
    )
    .await?;
    let invitation = links::invite(&owner, &dealer, world.db.clock().now()).await?;
    let claimed = links::claim(
        &machine,
        Claim {
            secret: invitation.secret,
            business_id: "biz-1".into(),
            business_name: "Ege Kafe".into(),
        },
        world.db.clock().now(),
    )
    .await?;
    let caller = links::caller(&world.handle, &claimed.secret)
        .await?
        .expect("a caller");
    let dealer_ctx = machine.acting_for("dealer", &caller.link)?;

    // 7 × 100 × 1.2 = 840.00 held under a 1,000.00 credit limit.
    let held = orders::place(
        &dealer_ctx,
        &caller,
        NewOrder {
            lines: vec![OrderLine {
                sku: "PAPER".into(),
                qty: d("7"),
            }],
            note: None,
            reference: None,
        },
    )
    .await?;
    let sales = xlarge_module_sales::orders::create(
        &owner,
        xlarge_module_sales::orders::NewOrder {
            partner: dealer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    xlarge_module_sales::orders::add_line(
        &owner,
        xlarge_module_sales::model::NewLine {
            id: sales.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("Filter paper".into()),
            qty: d("7"),
            unit: None,
            unit_price: Some(d("100.00")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let sales = xlarge_module_sales::orders::get(&world.owner, &sales.row.id).await?;
    xlarge_module_sales::orders::confirm(
        &owner,
        xlarge_module_sales::model::At {
            id: sales.row.id.clone(),
            version: sales.row.version,
        },
    )
    .await?;
    orders::made(&dealer_ctx, &caller, &held.id, &sales.row.id).await?;

    // A draft invoice does not release the hold yet.
    let draft = xlarge_module_invoice::invoices::from_order(&owner, &sales.row.id).await?;
    orders::release(&owner, &dealer).await?;
    let still_held = orders::one(&world.handle, &caller.link, &held.id)
        .await?
        .expect("the order stays");
    assert_eq!(still_held.state, "held", "draft invoice leaves the hold");

    // Issue the order's invoice, then write 205 newer issued invoices for the
    // same dealer so the order's invoice falls past the 200-row portal list.
    let issued = xlarge_module_invoice::invoices::issue(
        &owner,
        xlarge_module_invoice::model::Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let mut query = String::new();
    for n in 1..=205u32 {
        let seq = 1000 + n;
        query.push_str(&format!(
            "CREATE type::record('invoice', 'later{n}') SET
                 company = type::record('company', 'the'),
                 number = 'EAR2026{seq:09}',
                 profile = 'earsiv',
                 state = 'issued',
                 kind = 'sale',
                 partner = type::record('partner', $partner),
                 currency = 'TRY',
                 base_currency = 'TRY',
                 places = 2,
                 written_on = '2026-10-13',
                 issued_on = '2026-10-13',
                 due_on = '2026-10-13',
                 payment_days = 0,
                 customer_name = 'Aegean Supply',
                 customer_country = 'TR',
                 customer_e_invoice = false,
                 created_by = type::record('app_user', $user),
                 created_at = d'2099-01-01T00:{:02}:{:02}Z';\n",
            n / 60,
            n % 60,
        ));
    }
    world
        .handle
        .conn()
        .query(query)
        .bind(("partner", dealer.clone()))
        .bind(("user", owner.principal().user.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;

    let recent =
        xlarge_module_invoice::published::issued_for_customer(&world.handle, &dealer).await?;
    assert!(
        !recent.iter().any(|row| row.row.id == issued.row.id),
        "the order's invoice is now past the 200-row portal window"
    );

    // Owed reads the open invoice alone (840.00), not the invoice plus the hold,
    // and marks the dealer order released.
    let (owed, currency) = orders::owed(&owner, &dealer).await?;
    assert_eq!((owed, currency.as_str()), (d("840.00"), "TRY"));
    let released = orders::one(&world.handle, &caller.link, &held.id)
        .await?
        .expect("the order stays");
    assert_eq!(released.state, "released");

    xlarge_platform::entitlement::revoke(&world.db, "acme", "invoice").await?;
    let off = Ctx::system(&world.db, &files, "acme")
        .await?
        .acting_for("dealer", &caller.link)?;
    let refused = orders::place(
        &off,
        &caller,
        NewOrder {
            lines: vec![OrderLine {
                sku: "PAPER".into(),
                qty: d("2"),
            }],
            note: None,
            reference: None,
        },
    )
    .await
    .expect_err("the issued invoice still counts");
    assert_eq!(refused.code, "dealers.over_credit");
    assert_eq!(d(&refused.params["left"]), d("160"));
    xlarge_platform::entitlement::grant(&world.db, "acme", "invoice", None, None).await?;

    // Once that invoice is paid, the full credit limit is open again.
    xlarge_module_invoice::published::record_payment(
        &owner,
        xlarge_module_invoice::published::NewPayment {
            id: issued.row.id,
            paid_on: "2026-10-13".into(),
            amount: d("840.00"),
            method: "transfer".into(),
            reference: None,
        },
    )
    .await?;
    let next = orders::place(
        &dealer_ctx,
        &caller,
        NewOrder {
            lines: vec![OrderLine {
                sku: "PAPER".into(),
                qty: d("7"),
            }],
            note: None,
            reference: None,
        },
    )
    .await?;
    assert_eq!(next.amount, d("840.00"));
    Ok(())
}
