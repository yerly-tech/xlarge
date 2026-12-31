//! Packages (spec 181, slice 6). What is packed stays the package's contents
//! when the package moves from the stock shelf to the packing shelf, and the
//! label's SSCC checks.

use rust_decimal::Decimal;
use xlarge_module_products::model::NewRecord;
use xlarge_module_stock::model::NewLocation;
use xlarge_module_stock::packages::{self, NewPackage, NewPackageType, PackLine};
use xlarge_module_stock::routes;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    _db: Db,
    handle: Handle,
    keeper: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn world() -> Result<World> {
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    let keeper = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for module in ["sales", "stock"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let grant = identity::sign_in(&handle, "keeper@example.com", "a long enough password").await?;
    let _ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    xlarge_module_stock::actions::add_location(
        &handle,
        NewLocation {
            code: "PACK".into(),
            name: "Packing".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: Some("STOCK".into()),
        },
    )
    .await?;
    Ok(World {
        _db: db,
        handle,
        keeper: keeper.id,
    })
}

async fn on_hand(world: &World, place: &str) -> Result<Decimal> {
    let id = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("the product")
        .id;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE qty FROM stock_on_hand
             WHERE product = type::record('product', $product) AND location.code = $place",
        )
        .bind(("product", id))
        .bind(("place", place.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<Decimal> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(rows.into_iter().sum())
}

#[tokio::test]
async fn a_package_carries_its_contents_from_stock_to_packing() -> Result<()> {
    let world = world().await?;
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("5"), "2026-10-02").await?;
    let kind = packages::add_package_type(
        &world.handle,
        NewPackageType {
            name: "Small box".into(),
            kind: "box".into(),
            length_mm: Some(400),
            width_mm: Some(300),
            height_mm: Some(200),
            max_weight_g: Some(10_000),
        },
    )
    .await?;
    let packed = packages::pack(
        &world.handle,
        NewPackage {
            code: "P-1".into(),
            package_type: Some(kind.id),
            location: "STOCK".into(),
            lines: vec![PackLine {
                sku: "ACID".into(),
                lot: None,
                qty: d("5"),
            }],
        },
    )
    .await?;
    assert_eq!(packed.location, "STOCK");
    assert_eq!(packed.lines.len(), 1);
    assert_eq!(packed.lines[0].qty, d("5"));
    assert_eq!(packed.kind.as_deref(), Some("box"));
    assert!(packages::sscc_checks(&packed.sscc));
    // There is enough on the shelf for two packages, but only one was sent.
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("5"), "2026-10-02").await?;
    let stopped = xlarge_platform::db::stopped_after(
        |body| body.contains("CREATE type::record('stock_move'"),
        packages::move_package(&world.handle, &world.keeper, "P-1", "PACK", "2026-10-02"),
    )
    .await;
    assert!(stopped.is_none());
    let moved =
        packages::move_package(&world.handle, &world.keeper, "P-1", "PACK", "2026-10-02").await?;
    assert_eq!(moved.location, "PACK");
    assert_eq!(moved.lines[0].sku, "ACID");
    assert_eq!(moved.lines[0].qty, d("5"));
    assert_eq!(moved.sscc, packed.sscc);
    assert_eq!(on_hand(&world, "PACK").await?, d("5"));
    assert_eq!(on_hand(&world, "STOCK").await?, d("5"));
    let label = packages::package(&world.handle, "p-1").await?;
    assert_eq!(label.code, "P-1");
    assert!(packages::sscc_checks(&label.sscc));
    Ok(())
}

#[tokio::test]
async fn a_package_inside_a_package_moves_as_one() -> Result<()> {
    let world = world().await?;
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("5"), "2026-10-02").await?;
    let kind = packages::add_package_type(
        &world.handle,
        NewPackageType {
            name: "Crate".into(),
            kind: "box".into(),
            length_mm: None,
            width_mm: None,
            height_mm: None,
            max_weight_g: None,
        },
    )
    .await?;
    let outer = packages::pack(
        &world.handle,
        NewPackage {
            code: "OUT".into(),
            package_type: Some(kind.id.clone()),
            location: "STOCK".into(),
            lines: vec![PackLine {
                sku: "ACID".into(),
                lot: None,
                qty: d("3"),
            }],
        },
    )
    .await?;
    let _inner = packages::pack(
        &world.handle,
        NewPackage {
            code: "IN".into(),
            package_type: Some(kind.id),
            location: "STOCK".into(),
            lines: vec![PackLine {
                sku: "ACID".into(),
                lot: None,
                qty: d("2"),
            }],
        },
    )
    .await?;
    packages::move_package(&world.handle, &world.keeper, "IN", "PACK", "2026-10-02").await?;
    let stopped = xlarge_platform::db::stopped_after(
        |body| body.contains("CREATE type::record('stock_move'"),
        packages::nest(&world.handle, &world.keeper, "IN", "OUT", "2026-10-02"),
    )
    .await;
    assert!(stopped.is_none());
    let nested = packages::package(&world.handle, "IN").await?;
    assert_eq!(nested.parent.as_deref(), Some(outer.id.as_str()));
    let refused = packages::nest(&world.handle, &world.keeper, "OUT", "IN", "2026-10-02").await;
    match refused {
        Err(err) => assert_eq!(err.code, "stock.package_cycle"),
        Ok(answer) => panic!("expected a cycle, got {answer:?}"),
    }
    packages::move_package(&world.handle, &world.keeper, "OUT", "PACK", "2026-10-02").await?;
    let outer = packages::package(&world.handle, "OUT").await?;
    let inner = packages::package(&world.handle, "IN").await?;
    assert_eq!(outer.location, "PACK");
    assert_eq!(inner.location, "PACK");
    assert_eq!(on_hand(&world, "PACK").await?, d("5"));
    assert_eq!(on_hand(&world, "STOCK").await?, Decimal::ZERO);
    Ok(())
}
