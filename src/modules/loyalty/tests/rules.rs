//! Every rule this module promises, with a test that tries to break it.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_loyalty::actions;
use xlarge_module_loyalty::model::{
    Apply, CardFilter, Earn, NewCard, NewCode, NewProgram, NewReward, RedeemReward, TopUp,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    owner: Ctx,
    customer: String,
    user: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

/// Applying a code moves money and can spend a single-use code, so the person
/// confirms it.
#[test]
fn applying_a_code_asks_for_confirmation() {
    let apply = actions::definitions()
        .into_iter()
        .find(|action| action.name == "loyalty.apply")
        .expect("loyalty.apply");
    assert!(apply.confirm);
}

async fn person(db: &Db, handle: &Handle, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn ready() -> Result<World> {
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
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_accounting::posting::seed(&handle).await?;
    xlarge_module_pos::migrate(&handle).await?;
    xlarge_module_pos::extend(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "loyalty", Some("a test".into()), None)
        .await?;
    let owner = person(&db, &handle, "owner@example.com", Role::Owner).await?;
    let user = owner.principal().user.clone();
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    let product = xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    xlarge_module_sales::actions::set_price(
        &owner,
        serde_json::from_value(json!({
            "id": format!("product:{}", product.id), "price": "100", "vat": "KDV20"
        }))
        .expect("a price"),
    )
    .await?;
    xlarge_module_stock::published::receive(
        &handle,
        &user,
        xlarge_module_stock::published::Receiving {
            sku: "PAPER".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d("5"),
            unit: None,
            value: d("200"),
            reference: "R-1".into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await?;
    xlarge_module_loyalty::migrate(&handle).await?;
    xlarge_module_loyalty::extend(&handle).await?;
    let till = xlarge_module_pos::counter::add_till(
        &handle,
        xlarge_module_pos::model::NewTill {
            name: "Front counter".into(),
            shelf: "STOCK".into(),
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?
    .id;
    xlarge_module_pos::counter::open_session(
        &owner,
        xlarge_module_pos::model::NewSession {
            till,
            opening_cash: Some(d("0")),
            pin: None,
        },
    )
    .await?;
    Ok(World {
        handle,
        owner,
        customer,
        user,
    })
}

fn program(kind: &str) -> NewProgram {
    NewProgram {
        code: format!("{}-1", kind.to_uppercase()),
        name: kind.into(),
        kind: kind.into(),
        points_per_kurus: Some(d("0.01")),
        percent: Some(d("10")),
        buy_qty: Some(2),
        get_qty: Some(1),
        product: None,
    }
}

#[tokio::test]
async fn a_single_use_code_is_spent_once_in_the_database() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("discount")).await?;
    let code = actions::issue_code(
        &world.handle,
        NewCode {
            code: "WELCOME10".into(),
            program: made.id.clone(),
            partner: None,
            percent: None,
            single_use: true,
        },
    )
    .await?;
    let quote = quote(&world, "TKF-2026-0001", "1000").await?;
    let applied = actions::apply(
        &world.owner,
        Apply {
            code: "WELCOME10".into(),
            document_kind: "quote".into(),
            document: quote.clone(),
            amount_kurus: None,
        },
    )
    .await?;
    assert_eq!(
        applied.amount_kurus, 12_000,
        "ten per cent of 1200 gross, in whole kurus"
    );
    let after = xlarge_module_sales::actions::get(&world.handle, &quote).await?;
    assert_eq!(after.gross, d("1080.00"), "1000 net plus 20% VAT less 120");

    let second = actions::apply(
        &world.owner,
        Apply {
            code: "WELCOME10".into(),
            document_kind: "quote".into(),
            document: quote.clone(),
            amount_kurus: None,
        },
    )
    .await
    .expect_err("a spent code must be refused");
    assert_eq!(second.code, "loyalty.code_used");

    let refused = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('loyalty_code', $id) SET used_on = time::now(),
                 version = version + 1",
        )
        .bind(("id", code.id))
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check();
    assert!(
        refused.is_err(),
        "the database refuses a second use on its own"
    );
    Ok(())
}

/// The document currency sets the minor-unit scale: JPY has no places and KWD
/// has three. The same 120 gross and 10% discount stay exact in each.
#[tokio::test]
async fn discounts_use_the_document_currencys_minor_units() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("discount")).await?;
    for (currency, expected, gross) in [("JPY", 12, "108"), ("KWD", 12_000, "108.000")] {
        let code_text = format!("TEN-{currency}");
        actions::issue_code(
            &world.handle,
            NewCode {
                code: code_text.clone(),
                program: made.id.clone(),
                partner: None,
                percent: None,
                single_use: true,
            },
        )
        .await?;
        let quote = quote_in(&world, &format!("Q-{currency}"), "100", currency).await?;
        let applied = actions::apply(
            &world.owner,
            Apply {
                code: code_text,
                document_kind: "quote".into(),
                document: quote.clone(),
                amount_kurus: None,
            },
        )
        .await?;
        assert_eq!(applied.amount_kurus, expected, "{currency}");
        let after = xlarge_module_sales::actions::get(&world.handle, &quote).await?;
        assert_eq!(after.gross, d(gross), "{currency}");
    }
    Ok(())
}

/// A sent quote refuses the discount. The spend is in that same transaction,
/// so the code is still unused afterwards.
#[tokio::test]
async fn a_code_stays_unspent_when_the_document_refuses_the_discount() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("discount")).await?;
    let issued = actions::issue_code(
        &world.handle,
        NewCode {
            code: "ONCE".into(),
            program: made.id,
            partner: None,
            percent: None,
            single_use: true,
        },
    )
    .await?;
    let id = quote(&world, "TKF-2026-0009", "1000").await?;
    let before = xlarge_module_sales::actions::get(&world.handle, &id).await?;
    xlarge_module_sales::actions::send(
        &world.owner,
        xlarge_module_sales::model::At {
            id: id.clone(),
            version: before.row.version,
        },
    )
    .await?;
    let refused = actions::apply(
        &world.owner,
        Apply {
            code: "ONCE".into(),
            document_kind: "quote".into(),
            document: id.clone(),
            amount_kurus: None,
        },
    )
    .await
    .expect_err("a sent quote takes no discount");
    assert_eq!(refused.code, "sales.loyalty_only_on_a_draft");
    let still = actions::code(&world.handle, &issued.id).await?;
    assert!(
        still.used_on.is_none(),
        "the spend rolled back with the discount"
    );
    let after = xlarge_module_sales::actions::get(&world.handle, &id).await?;
    assert_eq!(after.row.loyalty_discount, before.row.loyalty_discount);
    assert_eq!(after.gross, before.gross);
    Ok(())
}

#[tokio::test]
async fn a_gift_card_pays_a_till_sale_and_its_balance_falls() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("gift_card")).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "GIFT-1".into(),
            program: made.id,
            partner: Some(world.customer.clone()),
            kind: Some("gift_card".into()),
            points: None,
            balance_kurus: Some(50_000),
        },
        Some(&world.user),
    )
    .await?;
    assert_eq!(card.balance_kurus, 50_000);
    let topped = actions::top_up(
        &world.handle,
        TopUp {
            id: card.id.clone(),
            version: card.version,
            amount_kurus: 25_000,
        },
        Some(&world.user),
    )
    .await?;
    assert_eq!(topped.balance_kurus, 75_000);

    let till =
        xlarge_module_pos::counter::tills(&world.handle, xlarge_platform::page::Page::default())
            .await?
            .rows
            .into_iter()
            .next()
            .expect("a till")
            .id;
    let sale = xlarge_module_pos::counter::open(
        &world.owner,
        xlarge_module_pos::model::NewSale {
            till,
            partner: Some(world.customer.clone()),
        },
    )
    .await?;
    let sale = xlarge_module_pos::counter::add_line(
        &world.owner,
        xlarge_module_pos::model::NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("2"),
            price: None,
        },
    )
    .await?;
    assert_eq!(sale.gross, d("240.00"));
    let applied = actions::apply(
        &world.owner,
        Apply {
            code: "GIFT-1".into(),
            document_kind: "sale".into(),
            document: sale.row.id.clone(),
            amount_kurus: Some(20_000),
        },
    )
    .await?;
    assert_eq!(applied.amount_kurus, 20_000);
    assert_eq!(applied.balance_kurus, 55_000);
    let after = xlarge_module_pos::counter::sale(&world.owner, &sale.row.id).await?;
    assert_eq!(after.gross, d("40.00"), "240 less 200");
    Ok(())
}

#[tokio::test]
async fn points_are_earned_from_what_kurus_were_spent() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("points")).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "POINTS-1".into(),
            program: made.id,
            partner: Some(world.customer.clone()),
            kind: Some("points".into()),
            points: None,
            balance_kurus: None,
        },
        Some(&world.user),
    )
    .await?;
    let quote = quote(&world, "TKF-2026-0100", "1000").await?;
    let earned = actions::earn(
        &world.owner,
        Earn {
            card: "POINTS-1".into(),
            document_kind: "quote".into(),
            document: quote,
        },
    )
    .await?;
    // 1200.00 gross is 120000 kurus, at 0.01 points a kurus.
    assert_eq!(earned.points, 1200);
    let history = actions::history(
        &world.handle,
        xlarge_platform::page::Page::default(),
        xlarge_module_loyalty::model::Filter {
            card: Some(card.id),
            ..Default::default()
        },
    )
    .await?;
    assert!(history.rows.iter().any(|row| row.kind == "earn"));
    Ok(())
}

#[tokio::test]
async fn a_reward_spends_points_once_and_the_history_is_kept() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("points")).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "POINTS-2".into(),
            program: made.id.clone(),
            partner: None,
            kind: Some("points".into()),
            points: Some(50),
            balance_kurus: None,
        },
        None,
    )
    .await?;
    // A card without a partner is still searchable by code, even on a miss.
    for (query, wanted) in [(" oints ", 1), ("absent", 0)] {
        let page = Page {
            query: Some(query.into()),
            ..Page::default()
        };
        let found = actions::cards(&world.handle, page, CardFilter::default()).await?;
        assert_eq!(found.rows.len(), wanted, "{query}");
    }
    let reward = actions::add_reward(
        &world.handle,
        NewReward {
            program: made.id,
            name: "Free coffee".into(),
            kind: "discount".into(),
            points_cost: 20,
            percent: Some(d("10")),
            amount_kurus: None,
            product: None,
        },
    )
    .await?;
    let taken = actions::redeem_reward(
        &world.owner,
        RedeemReward {
            card: card.id.clone(),
            reward: reward.id,
        },
    )
    .await?;
    assert_eq!(taken.points, 20);
    let after = actions::card(&world.handle, &card.id).await?;
    assert_eq!(after.points, 30);
    let refused = world
        .handle
        .conn()
        .query("UPDATE type::record('loyalty_history', $id) SET points = 0")
        .bind(("id", history_id(&world).await?))
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check();
    assert!(refused.is_err(), "history is append-only");
    Ok(())
}

#[tokio::test]
async fn a_blank_name_and_a_duplicate_code_are_refused() -> Result<()> {
    let world = ready().await?;
    let mut bad = program("points");
    bad.name = "   ".into();
    let err = actions::add_program(&world.handle, bad)
        .await
        .expect_err("a blank name is refused");
    assert_eq!(err.code, "db.invalid_value");

    let made = actions::add_program(&world.handle, program("discount")).await?;
    let err = actions::add_program(&world.handle, program("discount"))
        .await
        .expect_err("a duplicate code is refused");
    assert_eq!(err.code, "loyalty.program_taken");
    let _ = made;
    Ok(())
}

#[tokio::test]
async fn every_screen_this_module_ships_is_drawable() -> Result<()> {
    for (name, text) in xlarge_module_loyalty::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        assert_eq!(def.surface, name);
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    Ok(())
}

async fn quote(world: &World, code: &str, price: &str) -> Result<String> {
    quote_in(world, code, price, "TRY").await
}

async fn quote_in(world: &World, code: &str, price: &str, currency: &str) -> Result<String> {
    let id = xlarge_platform::ids::new_id();
    world
        .handle
        .guarded(
            "CREATE type::record('quote', $id) SET
                 code = $code, partner = type::record('partner', $partner),
                 currency = $currency, state = 'draft',
                 created_by = type::record('app_user', $by);
             CREATE quote_line SET quote = type::record('quote', $id), position = 1,
                 description = 'Work', qty = 1dec, unit_price = <decimal>$price,
                 discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;",
        )
        .bind("id", id.clone())
        .bind("code", code.to_string())
        .bind("partner", world.customer.clone())
        .bind("currency", currency.to_string())
        .bind("by", world.user.clone())
        .bind("price", price.to_string())
        .run()
        .await?;
    Ok(id)
}

async fn history_id(world: &World) -> Result<String> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM loyalty_history ORDER BY id LIMIT 1")
        .await
        .map_err(xlarge_platform::AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(xlarge_platform::AppError::from)?;
    Ok(rows.into_iter().next().unwrap_or_default())
}

/// Rows written at the former major-unit scale move once to whole minor units
/// (spec 200): a 500.00 balance is 50,000 kurus, and a redemption and a
/// history row move the same way, exactly.
#[tokio::test]
async fn old_money_rows_migrate_once_to_whole_minor_units() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("gift_card")).await?;
    // Rewind the money columns to their former decimal scale and write the rows
    // an older build wrote. Offering the schema again is what moves them.
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE min_spend_kurus ON loyalty_rule TYPE decimal DEFAULT 0dec
                 ASSERT $value >= 0dec;
             DEFINE FIELD OVERWRITE amount_kurus ON loyalty_reward TYPE option<decimal>
                 ASSERT $value = NONE OR $value >= 0dec;
             DEFINE FIELD OVERWRITE balance_kurus ON loyalty_card TYPE decimal DEFAULT 0dec
                 ASSERT $value >= 0dec;
             DEFINE FIELD OVERWRITE amount_kurus ON loyalty_redemption TYPE decimal READONLY
                 ASSERT $value >= 0dec;
             DEFINE FIELD OVERWRITE amount_kurus ON loyalty_history TYPE decimal DEFAULT 0dec;
             UPDATE _schema_version:loyalty SET fingerprint = NONE;",
        )
        .await?
        .check()?;
    let card_id = xlarge_platform::ids::new_id();
    world
        .handle
        .guarded(
            "CREATE loyalty_rule SET
                 company = type::record('company', 'the'),
                 program = type::record('loyalty_program', $program),
                 name = 'Old rule', kind = 'min_spend', min_spend_kurus = 100dec;
             CREATE loyalty_reward SET
                 company = type::record('company', 'the'),
                 program = type::record('loyalty_program', $program),
                 name = 'Old reward', kind = 'gift', points_cost = 10, amount_kurus = 50dec;
             CREATE type::record('loyalty_card', $card) SET
                 company = type::record('company', 'the'),
                 code = 'OLD-CARD', program = type::record('loyalty_program', $program),
                 kind = 'gift_card', points = 0, balance_kurus = 500dec;
             CREATE loyalty_redemption SET
                 company = type::record('company', 'the'),
                 subject = 'old-code', document_kind = 'quote', document = 'q-1',
                 amount_kurus = 200dec, by = type::record('app_user', $by);
             CREATE loyalty_history SET
                 company = type::record('company', 'the'),
                 program = type::record('loyalty_program', $program),
                 card = type::record('loyalty_card', $card), kind = 'issue',
                 points = 0, amount_kurus = 500dec;",
        )
        .bind("card", card_id.clone())
        .bind("program", made.id.clone())
        .bind("by", world.user.clone())
        .run()
        .await?;
    xlarge_module_loyalty::migrate(&world.handle).await?;
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:loyalty SET fingerprint = NONE")
        .await?
        .check()?;
    xlarge_module_loyalty::migrate(&world.handle).await?;
    xlarge_module_loyalty::migrate(&world.handle).await?;

    let card = actions::card(&world.handle, &card_id).await?;
    assert_eq!(card.balance_kurus, 50_000);
    let history = actions::history(
        &world.handle,
        xlarge_platform::page::Page::default(),
        xlarge_module_loyalty::model::Filter {
            card: Some(card_id),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(history.rows[0].amount_kurus, 50_000);
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE amount_kurus FROM loyalty_redemption WHERE subject = 'old-code'")
        .await
        .map_err(xlarge_platform::AppError::from)?;
    let redemption: Vec<i64> = response.take(0).map_err(xlarge_platform::AppError::from)?;
    assert_eq!(redemption, vec![20_000]);
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE min_spend_kurus FROM loyalty_rule WHERE name = 'Old rule';
             SELECT VALUE amount_kurus FROM loyalty_reward WHERE name = 'Old reward';",
        )
        .await
        .map_err(xlarge_platform::AppError::from)?;
    let rule: Vec<i64> = response.take(0).map_err(xlarge_platform::AppError::from)?;
    let reward: Vec<i64> = response.take(1).map_err(xlarge_platform::AppError::from)?;
    assert_eq!(rule, vec![10_000]);
    assert_eq!(reward, vec![5_000]);

    let refused = world
        .handle
        .conn()
        .query("UPDATE loyalty_redemption SET amount_kurus = 1 WHERE subject = 'old-code'")
        .await?
        .check();
    assert!(refused.is_err(), "a migrated redemption stays frozen");
    let refused = world
        .handle
        .conn()
        .query("UPDATE type::record('loyalty_history', $id) SET amount_kurus = 1")
        .bind(("id", history_id(&world).await?))
        .await?
        .check();
    assert!(refused.is_err(), "migrated history stays append-only");
    Ok(())
}

/// A second earn of the same card and document adds nothing.
#[tokio::test]
async fn a_document_earns_points_once() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("points")).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "POINTS-ONCE".into(),
            program: made.id,
            partner: Some(world.customer.clone()),
            kind: Some("points".into()),
            points: None,
            balance_kurus: None,
        },
        Some(&world.user),
    )
    .await?;
    let quote = quote(&world, "TKF-2026-0200", "1000").await?;
    let earn = Earn {
        card: "POINTS-ONCE".into(),
        document_kind: "quote".into(),
        document: quote,
    };
    let first = actions::earn(&world.owner, earn.clone()).await?;
    let second = actions::earn(&world.owner, earn).await?;
    assert_eq!(first.points, 1200);
    assert_eq!(second.points, 1200);
    let history = actions::history(
        &world.handle,
        xlarge_platform::page::Page::default(),
        xlarge_module_loyalty::model::Filter {
            card: Some(card.id),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(
        history.rows.iter().filter(|row| row.kind == "earn").count(),
        1
    );
    Ok(())
}

/// A reward belongs to the card's program. Another program's reward is refused
/// and the points stay.
#[tokio::test]
async fn a_reward_from_another_program_is_refused() -> Result<()> {
    let world = ready().await?;
    let home = actions::add_program(&world.handle, program("points")).await?;
    let mut other = program("points");
    other.code = "POINTS-OTHER".into();
    other.name = "other".into();
    let other = actions::add_program(&world.handle, other).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "HOME".into(),
            program: home.id,
            partner: None,
            kind: Some("points".into()),
            points: Some(50),
            balance_kurus: None,
        },
        None,
    )
    .await?;
    let reward = actions::add_reward(
        &world.handle,
        NewReward {
            program: other.id,
            name: "Not yours".into(),
            kind: "discount".into(),
            points_cost: 10,
            percent: Some(d("10")),
            amount_kurus: None,
            product: None,
        },
    )
    .await?;
    let refused = actions::redeem_reward(
        &world.owner,
        RedeemReward {
            card: card.id.clone(),
            reward: reward.id,
        },
    )
    .await
    .expect_err("a reward from another program");
    assert_eq!(refused.code, "loyalty.wrong_program");
    let still = actions::card(&world.handle, &card.id).await?;
    assert_eq!(still.points, 50);
    Ok(())
}

/// The second page of history follows the time the cursor already carries.
#[tokio::test]
async fn history_s_second_page_follows_the_time() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("points")).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "POINTS-PAGE".into(),
            program: made.id,
            partner: Some(world.customer.clone()),
            kind: Some("points".into()),
            points: None,
            balance_kurus: None,
        },
        Some(&world.user),
    )
    .await?;
    let quote = quote(&world, "TKF-2026-0300", "1000").await?;
    actions::earn(
        &world.owner,
        Earn {
            card: "POINTS-PAGE".into(),
            document_kind: "quote".into(),
            document: quote,
        },
    )
    .await?;
    let filter = xlarge_module_loyalty::model::Filter {
        card: Some(card.id),
        ..Default::default()
    };
    let first = actions::history(
        &world.handle,
        xlarge_platform::page::Page {
            cursor: None,
            limit: Some(1),
            query: None,
        },
        filter.clone(),
    )
    .await?;
    assert_eq!(first.rows.len(), 1);
    let cursor = first.next_cursor.expect("a second history row");
    let second = actions::history(
        &world.handle,
        xlarge_platform::page::Page {
            cursor: Some(cursor),
            limit: Some(1),
            query: None,
        },
        filter,
    )
    .await?;
    assert_eq!(second.rows.len(), 1);
    assert_ne!(first.rows[0].id, second.rows[0].id);
    Ok(())
}

/// A second redemption of the same code on the same document is this module's
/// refusal, not a database error.
#[tokio::test]
async fn a_second_redemption_of_one_document_is_loyalty_s() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("discount")).await?;
    actions::issue_code(
        &world.handle,
        NewCode {
            code: "AGAIN".into(),
            program: made.id,
            partner: None,
            percent: None,
            single_use: false,
        },
    )
    .await?;
    let quote = quote(&world, "TKF-2026-0400", "1000").await?;
    let apply = Apply {
        code: "AGAIN".into(),
        document_kind: "quote".into(),
        document: quote.clone(),
        amount_kurus: None,
    };
    actions::apply(&world.owner, apply.clone()).await?;
    let second = actions::apply(&world.owner, apply)
        .await
        .expect_err("the same document is redeemed once");
    assert_eq!(second.code, "loyalty.already_redeemed", "{second:?}");
    Ok(())
}

/// Points that do not fit in a whole count are refused, and the card is left
/// as it was.
#[tokio::test]
async fn points_that_do_not_fit_are_refused() -> Result<()> {
    let world = ready().await?;
    let mut made = program("points");
    made.points_per_kurus = Some(d("100000000000000"));
    let made = actions::add_program(&world.handle, made).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "POINTS-BIG".into(),
            program: made.id,
            partner: Some(world.customer.clone()),
            kind: Some("points".into()),
            points: Some(7),
            balance_kurus: None,
        },
        Some(&world.user),
    )
    .await?;
    let quote = quote(&world, "TKF-2026-0500", "1000").await?;
    let refused = actions::earn(
        &world.owner,
        Earn {
            card: "POINTS-BIG".into(),
            document_kind: "quote".into(),
            document: quote,
        },
    )
    .await
    .expect_err("the points do not fit");
    assert_eq!(refused.code, "loyalty.points_overflow", "{refused:?}");
    let still = actions::card(&world.handle, &card.id).await?;
    assert_eq!(still.points, 7);
    Ok(())
}

/// A card is the kind its program is. A gift card issued as an e-wallet is refused.
#[tokio::test]
async fn a_card_takes_its_program_s_kind() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("gift_card")).await?;
    let refused = actions::issue_card(
        &world.handle,
        NewCard {
            code: "GIFT-KIND".into(),
            program: made.id,
            partner: None,
            kind: Some("ewallet".into()),
            points: None,
            balance_kurus: Some(10_000),
        },
        Some(&world.user),
    )
    .await
    .expect_err("the kind is the program's");
    assert_eq!(refused.code, "loyalty.bad_card_kind", "{refused:?}");
    assert_eq!(refused.field.as_deref(), Some("kind"));
    Ok(())
}

/// Eight issues of one text, cards and codes mixed, keep one row. The two
/// tables share one gate, so a code cannot take a card's text at the same time.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_code_and_a_card_cannot_share_a_text() -> Result<()> {
    let world = ready().await?;
    let cards = actions::add_program(&world.handle, program("gift_card")).await?;
    let mut discount = program("discount");
    discount.code = "DISCOUNT-2".into();
    let codes = actions::add_program(&world.handle, discount).await?;
    let mut sessions = Vec::new();
    for _ in 0..8 {
        sessions.push(world.handle.own_session().await?);
    }
    let mut tasks = Vec::new();
    for (index, session) in sessions.into_iter().enumerate() {
        let cards = cards.id.clone();
        let codes = codes.id.clone();
        tasks.push(tokio::spawn(async move {
            if index % 2 == 0 {
                actions::issue_card(
                    &session,
                    NewCard {
                        code: "shared".into(),
                        program: cards,
                        partner: None,
                        kind: Some("gift_card".into()),
                        points: None,
                        balance_kurus: Some(0),
                    },
                    None,
                )
                .await
                .map(|_| ())
            } else {
                actions::issue_code(
                    &session,
                    NewCode {
                        code: "shared".into(),
                        program: codes,
                        partner: None,
                        percent: None,
                        single_use: true,
                    },
                )
                .await
                .map(|_| ())
            }
        }));
    }
    let mut kept = 0;
    let mut taken = 0;
    for task in tasks {
        match task.await.expect("an issue panicked") {
            Ok(()) => kept += 1,
            Err(err) if err.code == "loyalty.card_taken" || err.code == "loyalty.code_taken" => {
                taken += 1
            }
            Err(err) => panic!("expected the text to be taken, got {err:?}"),
        }
    }
    assert_eq!(kept, 1, "the same text landed more than once");
    assert_eq!(taken, 7);
    Ok(())
}

#[tokio::test]
async fn offline_points_keep_the_sale_time_once() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("points")).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "POINTS-1".into(),
            program: made.id,
            partner: Some(world.customer.clone()),
            kind: Some("points".into()),
            points: None,
            balance_kurus: None,
        },
        Some(&world.user),
    )
    .await?;
    let ctx = &world.owner;
    let till = xlarge_module_pos::counter::tills(&world.handle, Page::default())
        .await?
        .rows
        .remove(0);
    ctx.db()
        .set_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("arrival"));
    let queue = serde_json::from_value(json!({
        "till":till.id, "tillNow":"2026-10-14T10:00:00Z",
        "sales":[{"key":"one","localCode":"L-1","partner":world.customer,
            "soldAt":"2026-10-13T11:00:00Z","cash":"120","lines":[{"product":"PAPER","qty":"1"}]}]
    }))
    .expect("queue");
    let sale = xlarge_module_pos::offline::flush(ctx, queue)
        .await?
        .sales
        .remove(0);
    for _ in 0..2 {
        let earned = actions::earn(
            ctx,
            Earn {
                card: card.code.clone(),
                document_kind: "sale".into(),
                document: sale.sale.row.id.clone(),
            },
        )
        .await?;
        assert_eq!(earned.points, 120);
    }
    let history = actions::history(
        &world.handle,
        Page::default(),
        xlarge_module_loyalty::model::Filter {
            card: Some(card.id),
            ..Default::default()
        },
    )
    .await?;
    let earned = history
        .rows
        .iter()
        .find(|row| row.kind == "earn")
        .expect("points entry");
    assert_eq!(earned.at.to_rfc3339(), "2026-10-13T10:00:00+00:00");
    Ok(())
}

#[tokio::test]
async fn review_offline_tender_does_not_spend_a_gift_card() -> Result<()> {
    let world = ready().await?;
    let made = actions::add_program(&world.handle, program("gift_card")).await?;
    let card = actions::issue_card(
        &world.handle,
        NewCard {
            code: "GIFT-1".into(),
            program: made.id,
            partner: Some(world.customer.clone()),
            kind: Some("gift_card".into()),
            points: None,
            balance_kurus: Some(50000),
        },
        Some(&world.user),
    )
    .await?;
    let ctx = &world.owner;
    let till = xlarge_module_pos::counter::tills(&world.handle, Page::default())
        .await?
        .rows
        .remove(0);
    ctx.db()
        .set_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("arrival"));
    let queue: xlarge_module_pos::model::OfflineQueue = serde_json::from_value(json!({
        "till":till.id,"tillNow":"2026-10-14T10:00:00Z",
        "sales":[{"key":"gift","localCode":"L-1","partner":world.customer,
        "soldAt":"2026-10-13T11:00:00Z","card":"120","lines":[{"product":"PAPER","qty":"1"}]}]
    }))
    .expect("queue");
    for _ in 0..2 {
        let sale = xlarge_module_pos::offline::flush(ctx, queue.clone())
            .await?
            .sales
            .remove(0);
        assert!(
            actions::apply(
                ctx,
                Apply {
                    code: card.code.clone(),
                    document_kind: "sale".into(),
                    document: sale.sale.row.id,
                    amount_kurus: Some(1000)
                }
            )
            .await
            .is_err()
        );
        assert_eq!(
            actions::card(&world.handle, &card.id).await?.balance_kurus,
            50000
        );
    }
    Ok(())
}
