//! A till belongs to one company (spec 189). Its sessions and its sales follow
//! it. A person who belongs only to one company does not see another's.

use rust_decimal::Decimal;
use serde_json::json;

use xlarge_module_pos::counter;
use xlarge_module_pos::model::{
    Advancing, Closing, GuestDecide, GuestLine, GuestOrderInput, NewFloor, NewLine, NewQuickKey,
    NewSale, NewSession, NewTable, NewTill, Paying, QuickKeyFilter, QuickKeyGone, Reversing,
    SaleFilter, Sending, SettingCourse, TableFilter, TicketFilter,
};
use xlarge_module_pos::published;
use xlarge_module_pos::restaurant;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity;
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;

use crate::rules::{self, ready};

fn page() -> Page {
    Page {
        limit: Some(50),
        ..Page::default()
    }
}

async fn open_as(db: &xlarge_platform::db::Db, token: &str) -> Result<Ctx> {
    Ctx::open(db, &Store::in_memory(), "acme", token).await
}

/// South's own warehouse, and the shelf its tills sell from.
async fn south_depot(south: &Ctx) -> Result<String> {
    let depot = json!({ "code": "SOUTH", "name": "South depot" });
    let depot = serde_json::from_value(depot).expect("a warehouse");
    xlarge_module_stock::warehouses::add_warehouse(south.handle(), depot).await?;
    Ok("SOUTH-STOCK".into())
}

#[tokio::test]
async fn a_till_and_its_sales_stay_behind_their_company() -> Result<()> {
    let world = ready().await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let home = open_as(&world.db, &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&world.handle, &session, &user, "south").await?;
    let south = open_as(&world.db, &grant.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));

    let till = counter::add_till(
        south.handle(),
        NewTill {
            name: "South counter".into(),
            shelf: south_depot(&south).await?,
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?;
    let opened = counter::open_session(
        &south,
        NewSession {
            till: till.id.clone(),
            opening_cash: Some(rules::d("0")),
            pin: None,
        },
    )
    .await?;
    let sale = counter::open(
        &south,
        NewSale {
            till: till.id.clone(),
            partner: None,
        },
    )
    .await?;

    let mut companies = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM type::record('pos_till', $till_id);
             SELECT VALUE record::id(company) FROM type::record('pos_session', $session_id);
             SELECT VALUE record::id(company) FROM type::record('pos_sale', $sale_id);",
        )
        .bind(("till_id", till.id.clone()))
        .bind(("session_id", opened.row.id.clone()))
        .bind(("sale_id", sale.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let till_company: Vec<String> = companies.take(0).map_err(AppError::from)?;
    let session_company: Vec<String> = companies.take(1).map_err(AppError::from)?;
    let sale_company: Vec<String> = companies.take(2).map_err(AppError::from)?;
    assert_eq!(till_company, vec!["south".to_string()]);
    assert_eq!(session_company, vec!["south".to_string()]);
    assert_eq!(sale_company, vec!["south".to_string()]);

    let south_tills = counter::tills(south.handle(), page()).await?;
    assert!(
        south_tills
            .rows
            .iter()
            .any(|row| row.name == "South counter")
    );

    identity::add_company_member(&world.handle, "the", &world.clerk.principal().user).await?;
    let clerk_grant =
        identity::sign_in(&world.handle, "clerk@example.com", "a long enough password").await?;
    let only_the = open_as(&world.db, &clerk_grant.token).await?;
    assert_eq!(only_the.companies(), vec!["the".to_string()]);

    let home_tills = counter::tills(only_the.handle(), page()).await?;
    assert!(
        home_tills
            .rows
            .iter()
            .any(|row| row.name == "Front counter")
    );
    assert!(
        home_tills
            .rows
            .iter()
            .all(|row| row.name != "South counter")
    );
    let hidden = counter::till(only_the.handle(), &till.id).await;
    match hidden {
        Err(err) => assert_eq!(err.code, "pos.no_such_till"),
        Ok(_) => panic!("a till of another company was visible"),
    }
    let hidden_session = counter::session_row(only_the.handle(), &opened.row.id).await;
    match hidden_session {
        Err(err) => assert_eq!(err.code, "pos.no_such_session"),
        Ok(_) => panic!("a session of another company was visible"),
    }
    let home_sales = counter::sales(&only_the, page(), SaleFilter::default()).await?;
    assert!(home_sales.rows.iter().all(|row| row.id != sale.row.id));
    Ok(())
}

/// A till and a completed sale written before the company field still belong
/// to `company:the`, with the sale's money unchanged. The backfill is an
/// update, and a completed sale refuses an update that moves its money, so
/// this is the case the rehearsal at bce99de4 tripped over (spec 198).
/// The old till also has no discount limit, and the old sale no loyalty
/// amount and no tip: those are none, and the backfill writes nought.
#[tokio::test]
async fn an_old_till_and_a_completed_sale_stay_with_the_company() -> Result<()> {
    let world = ready().await?;
    let by = world.owner.principal().user.clone();
    world
        .handle
        .conn()
        .query(
            "CREATE pos_sale SET
                 till = type::record('pos_till', $till),
                 state = 'completed',
                 sold = [{
                     product: 'paper', sku: 'REH-PAPER', name: 'Rehearsal paper',
                     qty: 1dec, list_price: 150dec, price: 150dec, vat: 'KDV20', rate: 20dec
                 }],
                 cash = 180dec,
                 by = type::record('app_user', $by),
                 version = 1,
                 completed_on = '2026-11-01';
             DEFINE FIELD OVERWRITE company ON pos_till TYPE option<record<company>>;
             DEFINE FIELD OVERWRITE discount_limit ON pos_till TYPE option<decimal>;
             DEFINE FIELD OVERWRITE company ON pos_session TYPE option<record<company>>;
             DEFINE FIELD OVERWRITE company ON pos_sale TYPE option<record<company>>;
             DEFINE FIELD OVERWRITE loyalty_discount ON pos_sale TYPE option<int>;
             DEFINE FIELD OVERWRITE tip ON pos_sale TYPE option<decimal>;
             UPDATE pos_till SET company = NONE, discount_limit = NONE, version = version + 1;
             UPDATE pos_session SET company = NONE, version = version + 1;
             UPDATE pos_sale SET company = NONE, loyalty_discount = NONE, tip = NONE,
                 version = version + 1 WHERE sold[0].sku = 'REH-PAPER';
             REMOVE FIELD IF EXISTS company ON pos_till;
             REMOVE FIELD IF EXISTS discount_limit ON pos_till;
             REMOVE FIELD IF EXISTS company ON pos_session;
             REMOVE FIELD IF EXISTS company ON pos_sale;
             REMOVE FIELD IF EXISTS loyalty_discount ON pos_sale;
             REMOVE FIELD IF EXISTS tip ON pos_sale;
             UPDATE _schema_version:pos SET fingerprint = NONE;",
        )
        .bind(("till", world.till.clone()))
        .bind(("by", by))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut gone = world
        .handle
        .conn()
        .query(
            "SELECT VALUE discount_limit = NONE FROM pos_till WHERE name = 'Front counter';
             SELECT VALUE loyalty_discount = NONE AND tip = NONE
                 FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';",
        )
        .await
        .map_err(AppError::from)?;
    let limit_gone: Vec<bool> = gone.take(0).map_err(AppError::from)?;
    let amounts_gone: Vec<bool> = gone.take(1).map_err(AppError::from)?;
    assert_eq!(
        limit_gone,
        vec![true],
        "the old till still has a discount limit"
    );
    assert_eq!(
        amounts_gone,
        vec![true],
        "the old sale still has a loyalty amount or a tip"
    );
    xlarge_module_pos::migrate(&world.handle).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM pos_till WHERE name = 'Front counter';
             SELECT VALUE record::id(company) FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';
             SELECT VALUE <string>cash FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';
             SELECT VALUE <string>sold[0].qty FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';
             SELECT VALUE <string>sold[0].price FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';
             SELECT VALUE <string>discount_limit FROM pos_till WHERE name = 'Front counter';
             SELECT VALUE <string>loyalty_discount FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';
             SELECT VALUE <string>tip FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';
             SELECT VALUE version FROM pos_till WHERE name = 'Front counter';
             SELECT VALUE version FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';",
        )
        .await
        .map_err(AppError::from)?;
    let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
    let sale_company: Vec<String> = response.take(1).map_err(AppError::from)?;
    let cash: Vec<String> = response.take(2).map_err(AppError::from)?;
    let qty: Vec<String> = response.take(3).map_err(AppError::from)?;
    let price: Vec<String> = response.take(4).map_err(AppError::from)?;
    let limit: Vec<String> = response.take(5).map_err(AppError::from)?;
    let loyalty: Vec<String> = response.take(6).map_err(AppError::from)?;
    let tip: Vec<String> = response.take(7).map_err(AppError::from)?;
    let till_version: Vec<i64> = response.take(8).map_err(AppError::from)?;
    let sale_version: Vec<i64> = response.take(9).map_err(AppError::from)?;
    assert_eq!(companies, vec!["the".to_string()]);
    assert_eq!(sale_company, vec!["the".to_string()]);
    assert_eq!(money(&cash), Decimal::from(180));
    assert_eq!(money(&qty), Decimal::from(1));
    assert_eq!(money(&price), Decimal::from(150));
    assert_eq!(money(&limit), Decimal::ZERO);
    assert_eq!(money(&loyalty), Decimal::ZERO);
    assert_eq!(money(&tip), Decimal::ZERO);
    // A line written before guest flags has neither key. The list still
    // answers, and an absent flag reads as not a guest and already confirmed.
    let listed = counter::sales(
        &world.owner,
        page(),
        SaleFilter {
            day: Some("2026-11-01".into()),
            till: None,
        },
    )
    .await?;
    assert_eq!(listed.rows.len(), 1);
    assert_eq!(listed.rows[0].lines[0].sku, "REH-PAPER");
    assert!(!listed.rows[0].lines[0].guest);
    assert!(listed.rows[0].lines[0].confirmed);
    let again = xlarge_module_pos::migrate(&world.handle).await?;
    assert!(!again, "a second migration wrote the pos schema again");
    let mut held = world
        .handle
        .conn()
        .query(
            "SELECT VALUE version FROM pos_till WHERE name = 'Front counter';
             SELECT VALUE version FROM pos_sale WHERE sold[0].sku = 'REH-PAPER';",
        )
        .await
        .map_err(AppError::from)?;
    let till_again: Vec<i64> = held.take(0).map_err(AppError::from)?;
    let sale_again: Vec<i64> = held.take(1).map_err(AppError::from)?;
    assert_eq!(till_again, till_version);
    assert_eq!(sale_again, sale_version);
    Ok(())
}

/// A completed sale's old major-unit loyalty amount moves to whole minor units
/// once. The completed-sale rule remains in force after the migration.
#[tokio::test]
async fn an_old_completed_sales_loyalty_discount_migrates_once() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .guarded(
            "DEFINE FIELD OVERWRITE loyalty_discount ON pos_sale TYPE decimal DEFAULT 0dec
                 ASSERT $value >= 0dec;
             CREATE type::record('pos_sale', 'old-loyalty') SET
                 till = type::record('pos_till', $till), state = 'completed',
                 sold = [{product: 'paper', sku: 'OLD-PAPER', name: 'Old paper',
                     qty: 1dec, list_price: 150dec, price: 150dec, vat: 'KDV20', rate: 20dec}],
                 cash = 168dec, loyalty_discount = 12dec,
                 by = type::record('app_user', $by), version = 1,
                 completed_on = '2026-11-01';
             UPDATE _schema_version:pos SET fingerprint = NONE;",
        )
        .bind("till", world.till.clone())
        .bind("by", world.owner.principal().user.clone())
        .run()
        .await?;
    xlarge_module_pos::migrate(&world.handle).await?;
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:pos SET fingerprint = NONE")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_pos::migrate(&world.handle).await?;
    xlarge_module_pos::migrate(&world.handle).await?;

    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE loyalty_discount FROM pos_sale
                 WHERE id = type::record('pos_sale', 'old-loyalty')",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let discount: Vec<i64> = response.take(0).map_err(AppError::from)?;
    assert_eq!(discount, [1200]);
    let refused = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('pos_sale', 'old-loyalty')
                 SET loyalty_discount = loyalty_discount + 1, version = version + 1",
        )
        .await
        .map_err(AppError::from)?
        .check();
    assert!(refused.is_err(), "the completed-sale guard stays in force");
    Ok(())
}

async fn pos_books(handle: &xlarge_platform::db::Handle) -> Result<Vec<(String, String)>> {
    let told = books_told(handle).await?;
    Ok(told
        .into_iter()
        .filter(|(document, _)| document.starts_with("pos_"))
        .collect())
}

async fn books_told(handle: &xlarge_platform::db::Handle) -> Result<Vec<(String, String)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT payload.document AS document, payload.company AS company
             FROM _outbox WHERE name = 'books.entry_due'",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                row["document"].as_str().unwrap_or_default().to_string(),
                row["company"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect())
}

#[tokio::test]
async fn a_sale_tells_the_books_its_own_company_not_the_one_working_now() -> Result<()> {
    let world = ready().await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let home = open_as(&world.db, &grant.token).await?;
    let user = home.principal().user.clone();
    let signed = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&signed),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&world.handle, &signed, &user, "south").await?;
    let south = open_as(&world.db, &grant.token).await?;

    let shelf = south_depot(&south).await?;
    xlarge_module_stock::published::receive(
        south.handle(),
        &user,
        xlarge_module_stock::published::Receiving {
            sku: "PAPER".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: shelf.clone(),
            qty: rules::d("1"),
            unit: None,
            value: rules::d("50"),
            reference: "S-1".into(),
            rate: None,
            variant: None,
        },
        "2026-10-01",
    )
    .await?;
    let till = counter::add_till(
        south.handle(),
        NewTill {
            name: "South counter".into(),
            shelf,
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?;
    let opened = counter::open_session(
        &south,
        NewSession {
            till: till.id.clone(),
            opening_cash: Some(rules::d("0")),
            pin: None,
        },
    )
    .await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Deniz Su", None, None)
            .await?;
    let draft = counter::open(
        &south,
        NewSale {
            till: till.id,
            partner: Some(customer),
        },
    )
    .await?;
    let draft = counter::add_line(
        &south,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "PAPER".into(),
            qty: rules::d("1"),
            price: None,
        },
    )
    .await?;

    // The person is working in the first company. The sale still belongs to south.
    identity::set_current_company(&world.handle, &signed, &user, "the").await?;
    let home = open_as(&world.db, &grant.token).await?;
    assert_eq!(home.current_company().as_deref(), Some("the"));
    let sold = counter::complete(
        &home,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(rules::d("40")),
            card: Some(rules::d("40")),
            transfer: Some(rules::d("40")),
        },
    )
    .await?;
    let told = pos_books(&world.handle).await?;
    assert_eq!(told.len(), 3, "{told:?}");
    assert!(
        told.iter().all(|(_, company)| company == "south"),
        "{told:?}"
    );

    // Its invoice is south's as well.
    xlarge_platform::entitlement::grant(&world.db, "acme", "invoice", None, None).await?;
    let home = open_as(&world.db, &grant.token).await?;
    let made = counter::invoice(&home, &sold.row.id).await?;
    let mut found = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM type::record('invoice', $id)")
        .bind(("id", made.invoice.clone()))
        .await
        .map_err(AppError::from)?;
    let company: Option<String> = found.take(0).map_err(AppError::from)?;
    assert_eq!(company.as_deref(), Some("south"));
    xlarge_module_invoice::published::drop_draft(&home, &made.invoice).await?;

    counter::reverse(
        &home,
        Reversing {
            id: sold.row.id.clone(),
            version: sold.row.version,
            reason: "Wrong item".into(),
        },
    )
    .await?;
    let told = pos_books(&world.handle).await?;
    assert_eq!(told.len(), 6, "{told:?}");
    assert!(
        told.iter().all(|(_, company)| company == "south"),
        "{told:?}"
    );

    let session = counter::session_row(home.handle(), &opened.row.id).await?;
    counter::close_session(
        &home,
        Closing {
            id: session.id,
            version: session.version,
            counted_cash: rules::d("10"),
            pin: None,
        },
    )
    .await?;
    let told = pos_books(&world.handle).await?;
    assert_eq!(told.len(), 7, "{told:?}");
    assert!(
        told.iter().all(|(_, company)| company == "south"),
        "{told:?}"
    );
    Ok(())
}

#[tokio::test]
async fn another_companys_kitchen_tables_and_quick_keys_stay_behind_its_till() -> Result<()> {
    let world = ready().await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let home = open_as(&world.db, &grant.token).await?;
    let user = home.principal().user.clone();
    let signed = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&signed),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&world.handle, &signed, &user, "south").await?;
    let south = open_as(&world.db, &grant.token).await?;

    let south_till = counter::add_till(
        south.handle(),
        NewTill {
            name: "South counter".into(),
            shelf: south_depot(&south).await?,
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?;
    let floor = restaurant::add_floor(
        &world.handle,
        NewFloor {
            name: "Ground floor".into(),
        },
    )
    .await?;
    let front = restaurant::add_table(
        &world.handle,
        NewTable {
            floor: floor.id.clone(),
            till: world.till.clone(),
            name: "Front 1".into(),
            seats: Some(2),
        },
    )
    .await?;
    let south_table = restaurant::add_table(
        south.handle(),
        NewTable {
            floor: floor.id.clone(),
            till: south_till.id.clone(),
            name: "South 1".into(),
            seats: Some(2),
        },
    )
    .await?;
    let mut product = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM product WHERE sku = 'PAPER' ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let product: Option<String> = product.take(0).map_err(AppError::from)?;
    let product = product.expect("the paper");
    let key = counter::add_quick_key(
        south.handle(),
        NewQuickKey {
            till: south_till.id.clone(),
            product,
            position: Some(1),
        },
    )
    .await?;

    counter::open_session(
        &south,
        NewSession {
            till: south_till.id.clone(),
            opening_cash: Some(rules::d("0")),
            pin: None,
        },
    )
    .await?;
    let order = restaurant::open_table(&south, &south_table.id).await?;
    let order = counter::add_line(
        &south,
        NewLine {
            id: order.row.id.clone(),
            version: order.row.version,
            product: "PAPER".into(),
            qty: rules::d("1"),
            price: None,
        },
    )
    .await?;
    let order = restaurant::set_course(
        &south,
        SettingCourse {
            id: order.row.id.clone(),
            version: order.row.version,
            position: 1,
            course: "starter".into(),
        },
    )
    .await?;
    let tickets = restaurant::send_to_kitchen(
        &south,
        Sending {
            id: order.row.id,
            version: order.row.version,
            course: Some("starter".into()),
        },
    )
    .await?;
    assert_eq!(tickets.len(), 1);
    let ticket = &tickets[0];

    let guest = published::guest_order(
        &world.handle,
        &south_table.qr_token,
        GuestOrderInput {
            lines: vec![GuestLine {
                sku: "PAPER".into(),
                qty: rules::d("1"),
                course: Some("main".into()),
            }],
            note: None,
        },
    )
    .await?;

    identity::add_company_member(&world.handle, "the", &world.clerk.principal().user).await?;
    let clerk_grant =
        identity::sign_in(&world.handle, "clerk@example.com", "a long enough password").await?;
    let clerk = open_as(&world.db, &clerk_grant.token).await?;
    assert_eq!(clerk.companies(), vec!["the".to_string()]);

    let listed = restaurant::tables(clerk.handle(), page(), TableFilter::default()).await?;
    let names: Vec<&str> = listed.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, vec!["Front 1"], "{names:?}");
    assert!(
        listed
            .rows
            .iter()
            .all(|row| row.qr_token != south_table.qr_token),
        "another company's QR was on the list"
    );
    assert_eq!(listed.rows[0].qr_token, front.qr_token);

    let kitchen = restaurant::tickets(clerk.handle(), page(), TicketFilter::default()).await?;
    assert!(
        kitchen.rows.iter().all(|row| row.id != ticket.id),
        "another company's kitchen ticket was listed"
    );
    let moved = restaurant::advance(
        &clerk,
        Advancing {
            id: ticket.id.clone(),
            version: ticket.version,
            state: "preparing".into(),
        },
    )
    .await;
    assert!(moved.is_err(), "advanced another company's ticket");
    let still = restaurant::tickets(&world.handle, page(), TicketFilter::default()).await?;
    let kept = still
        .rows
        .iter()
        .find(|row| row.id == ticket.id)
        .expect("the ticket");
    assert_eq!(kept.state, "new");

    let guests = restaurant::guest_orders(clerk.handle(), page(), None).await?;
    assert!(
        guests.rows.iter().all(|row| row.id != guest.id),
        "another company's guest order was listed"
    );
    let refused = restaurant::refuse_guest_order(
        &clerk,
        GuestDecide {
            id: guest.id.clone(),
            version: guest.version,
        },
    )
    .await;
    assert!(refused.is_err(), "refused another company's guest order");
    let pending = published::guest_order_row(&world.handle, &guest.id).await?;
    assert_eq!(pending.state, "pending");
    let opened = published::guest_order_row(clerk.handle(), &guest.id).await;
    assert_eq!(
        opened.expect_err("another company's guest order").code,
        "pos.no_such_guest_order"
    );

    let removed =
        counter::remove_quick_key(clerk.handle(), QuickKeyGone { id: key.id.clone() }).await;
    assert!(removed.is_err(), "removed another company's quick key");
    let keys = counter::quick_keys(
        &world.handle,
        QuickKeyFilter {
            till: south_till.id.clone(),
        },
    )
    .await?;
    assert_eq!(keys.len(), 1);
    let theirs = counter::quick_keys(
        clerk.handle(),
        QuickKeyFilter {
            till: south_till.id.clone(),
        },
    )
    .await?;
    assert!(theirs.is_empty(), "another company's quick keys were shown");

    let planted = restaurant::add_table(
        clerk.handle(),
        NewTable {
            floor: floor.id,
            till: south_till.id,
            name: "South 2".into(),
            seats: Some(2),
        },
    )
    .await;
    match planted {
        Err(err) => assert_eq!(err.code, "pos.no_such_till"),
        Ok(_) => panic!("a table was pointed at another company's till"),
    }
    Ok(())
}

fn money(values: &[String]) -> Decimal {
    assert_eq!(values.len(), 1, "expected one amount, got {values:?}");
    Decimal::from_str_exact(values[0].trim().trim_end_matches("dec"))
        .unwrap_or_else(|_| panic!("not money: {}", values[0]))
        .normalize()
}

/// What is wrong with a refusal, if anything. `asked` names another company's
/// record where it says THEIRS; the answer has to be `refusal`, and word for
/// word what the same question about a record that is not there is answered.
async fn wrongly_refused(
    registry: &Registry,
    who: &Ctx,
    (action, asked, theirs, refusal): (&str, serde_json::Value, &str, &str),
) -> Option<String> {
    let mut told = Vec::new();
    for about in [theirs, "not-there"] {
        let asked = asked.to_string().replace("THEIRS", about);
        let asked = serde_json::from_str(&asked).expect("an input");
        told.push(match registry.call(who, action, asked).await {
            Ok(answer) => format!("answered {answer}"),
            Err(err) => format!(
                "{} {} {:?} {:?}",
                err.code, err.status, err.field, err.params
            )
            .replace(about, "it"),
        });
    }
    let refused = told[0].starts_with(&format!("{refusal} "));
    (!refused || told[0] != told[1]).then(|| format!("{action} of {theirs}: {told:?}"))
}

/// What one company has at its till: a table and its menu code, a quick key, a
/// guest's order, an open order and its kitchen ticket, and the kiosk's code.
struct Counter {
    till: String,
    table: String,
    menu: String,
    key: String,
    guest: String,
    sale: String,
    ticket: String,
    kiosk: String,
}

fn text(value: &serde_json::Value) -> String {
    value.as_str().expect("a text").to_string()
}

async fn at_the_counter(
    registry: &Registry,
    world: &rules::World,
    who: &Ctx,
    (till, floor, product): (&str, &str, &str),
) -> Result<Counter> {
    let table = registry
        .call(
            who,
            "pos.add_table",
            json!({ "floor": floor, "till": till, "name": format!("Table of {till}") }),
        )
        .await?;
    let key = registry
        .call(
            who,
            "pos.add_quick_key",
            json!({ "till": till, "product": product }),
        )
        .await?;
    let guest = published::guest_order(
        &world.handle,
        table["qrToken"].as_str().expect("a menu code"),
        serde_json::from_value(json!({ "lines": [{ "sku": "PAPER", "qty": "1" }] }))
            .expect("an order"),
    )
    .await?;
    let opened = registry
        .call(who, "pos.open_table", json!({ "id": table["id"] }))
        .await?;
    let sale = registry
        .call(
            who,
            "pos.add_line",
            json!({ "id": opened["id"], "version": opened["version"], "product": "PAPER", "qty": "1" }),
        )
        .await?;
    let tickets = registry
        .call(
            who,
            "pos.send_to_kitchen",
            json!({ "id": sale["id"], "version": sale["version"] }),
        )
        .await?;
    let kiosk = registry
        .call(who, "pos.open_kiosk", json!({ "id": till }))
        .await?;
    Ok(Counter {
        till: till.to_string(),
        table: text(&table["id"]),
        menu: text(&table["qrToken"]),
        key: text(&key["id"]),
        guest: guest.id,
        sale: text(&sale["id"]),
        ticket: text(&tickets[0]["id"]),
        kiosk: text(&kiosk["code"]),
    })
}

/// Everything a refused write could have touched.
async fn at_the_tills(handle: &xlarge_platform::db::Handle) -> Result<Option<String>> {
    handle
        .conn()
        .query(
            "RETURN <string> [(SELECT * FROM pos_quick_key ORDER BY id),
                 (SELECT * FROM pos_table ORDER BY id),
                 (SELECT * FROM pos_guest_order ORDER BY id),
                 (SELECT * FROM pos_kitchen_ticket ORDER BY id),
                 (SELECT * FROM pos_kiosk_code ORDER BY id),
                 (SELECT * FROM pos_sale ORDER BY id)]",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// Every door on quick keys, tables, their menu codes and guests' orders,
/// asked by a person of one company about the other's till, both ways.
#[tokio::test]
async fn a_till_and_what_hangs_from_it_are_not_there_for_the_other_company() -> Result<()> {
    let world = ready().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_pos::actions::definitions())?;
    let mut people = Vec::new();
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    for companies in [&["the"][..], &["south"][..], &["the", "south"][..]] {
        let email = format!("{}@example.com", companies.join("-"));
        let person = identity::create_user(
            &world.handle,
            identity::NewUser {
                email: email.clone(),
                name: "Somebody".into(),
                role: identity::Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        for company in companies {
            identity::add_company_member(&world.handle, company, &person.id).await?;
        }
        let grant = identity::sign_in(&world.handle, &email, "a long enough password").await?;
        people.push(open_as(&world.db, &grant.token).await?);
    }
    let [first, south, both] = &people[..] else {
        panic!("three people");
    };
    let theirs = registry
        .call(
            south,
            "pos.add_till",
            json!({ "name": "South counter", "shelf": "STOCK" }),
        )
        .await;
    assert_eq!(
        theirs.expect_err("another company's shelf").code,
        "pos.no_such_shelf"
    );
    xlarge_module_stock::warehouses::add_warehouse(
        south.handle(),
        serde_json::from_value(json!({ "code": "SOUTH", "name": "South depot" }))
            .expect("a warehouse"),
    )
    .await?;
    let south_till = registry
        .call(
            south,
            "pos.add_till",
            json!({ "name": "South counter", "shelf": "SOUTH-STOCK" }),
        )
        .await?;
    let south_till = text(&south_till["id"]);
    registry
        .call(
            south,
            "pos.open_session",
            json!({ "till": south_till, "openingCash": "0" }),
        )
        .await?;
    let floor = registry
        .call(both, "pos.add_floor", json!({ "name": "Ground floor" }))
        .await?;
    let floor = text(&floor["id"]);
    let products: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM product WHERE sku = 'PAPER'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let product = products[0].as_str();
    let of_first = at_the_counter(&registry, &world, first, (&world.till, &floor, product)).await?;
    let of_south = at_the_counter(&registry, &world, south, (&south_till, &floor, product)).await?;

    let before = at_the_tills(&world.handle).await?;
    let mut wrong = Vec::new();
    for (who, other) in [(first, &of_south), (south, &of_first)] {
        let (till, table, guest) = (&other.till, &other.table, &other.guest);
        let version = published::guest_order_row(&world.handle, guest)
            .await?
            .version;
        for row in [
            (
                "pos.add_quick_key",
                json!({ "till": "THEIRS", "product": product }),
                till,
                "pos.no_such_till",
            ),
            (
                "pos.remove_quick_key",
                json!({ "id": "THEIRS" }),
                &other.key,
                "pos.no_such_quick_key",
            ),
            (
                "pos.table",
                json!({ "id": "THEIRS" }),
                table,
                "pos.no_such_table",
            ),
            (
                "pos.open_table",
                json!({ "id": "THEIRS" }),
                table,
                "pos.no_such_table",
            ),
            (
                "pos.add_table",
                json!({ "floor": floor, "till": "THEIRS", "name": "Planted" }),
                till,
                "pos.no_such_till",
            ),
            (
                "pos.guest_order",
                json!({ "id": "THEIRS" }),
                guest,
                "pos.no_such_guest_order",
            ),
            (
                "pos.accept_guest_order",
                json!({ "id": "THEIRS", "version": version }),
                guest,
                "pos.no_such_guest_order",
            ),
            (
                "pos.refuse_guest_order",
                json!({ "id": "THEIRS", "version": version }),
                guest,
                "pos.stale",
            ),
            (
                "pos.advance_ticket",
                json!({ "id": "THEIRS", "version": 1, "state": "ready" }),
                &other.ticket,
                "pos.stale",
            ),
            (
                "pos.send_to_kitchen",
                json!({ "id": "THEIRS", "version": 3 }),
                &other.sale,
                "pos.no_such_sale",
            ),
            (
                "pos.sale",
                json!({ "id": "THEIRS" }),
                &other.sale,
                "pos.no_such_sale",
            ),
            (
                "pos.open_kiosk",
                json!({ "id": "THEIRS" }),
                till,
                "pos.no_such_till",
            ),
            (
                "pos.customer_display",
                json!({ "id": "THEIRS" }),
                till,
                "pos.no_such_till",
            ),
        ] {
            let (action, asked, theirs, refusal) = row;
            wrong.extend(wrongly_refused(&registry, who, (action, asked, theirs, refusal)).await);
        }
        let keys = registry
            .call(who, "pos.quick_keys", json!({ "till": till }))
            .await?;
        assert_eq!(keys, json!([]), "as a till that is not there");
        for (action, asked) in [
            ("pos.tables", json!({})),
            ("pos.tables", json!({ "floor": floor })),
            ("pos.guest_orders", json!({})),
            ("pos.guest_orders", json!({ "state": "pending" })),
            ("pos.kitchen_tickets", json!({})),
            ("pos.kitchen_tickets", json!({ "table": table })),
        ] {
            let told = registry.call(who, action, asked).await?.to_string();
            for word in [
                till,
                table,
                guest,
                &other.menu,
                &other.kiosk,
                &other.sale,
                &other.ticket,
            ] {
                if told.contains(word.as_str()) {
                    wrong.push(format!("{action} shows {word}: {told}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(
        at_the_tills(&world.handle).await?,
        before,
        "a refused write wrote"
    );

    // Each on their own, somebody of both, and the server's own handle.
    for (who, own) in [
        (first, &of_first),
        (south, &of_south),
        (both, &of_first),
        (both, &of_south),
    ] {
        let table = registry
            .call(who, "pos.table", json!({ "id": own.table }))
            .await?;
        assert_eq!(table["qrToken"], json!(own.menu));
        let keys = registry
            .call(who, "pos.quick_keys", json!({ "till": own.till }))
            .await?;
        assert_eq!(keys[0]["id"], json!(own.key));
        registry
            .call(who, "pos.guest_order", json!({ "id": own.guest }))
            .await?;
        assert!(
            published::guest_order_row(&world.handle, &own.guest)
                .await
                .is_ok()
        );
    }
    for own in [&of_first, &of_south] {
        registry
            .call(
                both,
                "pos.accept_guest_order",
                json!({ "id": own.guest, "version": 1 }),
            )
            .await?;
        registry
            .call(both, "pos.remove_quick_key", json!({ "id": own.key }))
            .await?;
    }
    Ok(())
}

/// A till sells from a shelf of the company it is opened in, and from no other
/// its maker is in.
#[tokio::test]
async fn a_till_takes_a_shelf_of_its_own_company() -> Result<()> {
    let world = ready().await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let home = open_as(&world.db, &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    let mine = ["the".to_string()];
    let (handle, named) = (&world.handle, Some("the"));
    identity::add_company(
        handle,
        Some(&session),
        &user,
        &mine,
        named,
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(handle, &session, &user, "south").await?;
    let south = open_as(&world.db, &grant.token).await?;
    south_depot(&south).await?;
    identity::set_current_company(handle, &session, &user, "the").await?;
    let home = open_as(&world.db, &grant.token).await?;
    let till = |name: &str, shelf: &str| -> NewTill {
        serde_json::from_value(json!({ "name": name, "shelf": shelf })).expect("a till")
    };
    for (who, theirs, own) in [
        (&home, "SOUTH-STOCK", "STOCK"),
        (&south, "STOCK", "SOUTH-STOCK"),
    ] {
        let refused = counter::add_till(who.handle(), till("Back counter", theirs)).await;
        let refused = refused.expect_err("another company's shelf");
        assert_eq!(refused.code, "pos.no_such_shelf");
        assert_eq!(refused.field.as_deref(), Some("shelf"));
        let made = counter::add_till(who.handle(), till(&format!("Till at {own}"), own)).await?;
        assert_eq!(made.shelf, own);
    }
    Ok(())
}
