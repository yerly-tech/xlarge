//! The customer's account (spec 178, B14): their orders, with whether the
//! goods have left, and their addresses. Signing up ticks a box that links
//! to the workspace's privacy page. The page's words are not written here.

use rust_decimal::Decimal;
use xlarge_module_customer_portal::{account, actions};
use xlarge_module_partners::model::NewPlace;
use xlarge_module_sales::model::{At, NewLine};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant::{self, NewTenant};

struct World {
    db: Db,
    handle: Handle,
    staff: Ctx,
    written: String,
    silent: String,
}

async fn ready() -> Result<World> {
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
    xlarge_module_customer_portal::migrate(&handle).await?;
    for module in ["partners", "sales", "stock", "customer_portal"] {
        entitlement::grant(&db, "acme", module, None, None).await?;
    }
    identity::create_user(
        &handle,
        NewUser {
            email: "clerk@example.com".into(),
            name: "A clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "clerk@example.com", "a long enough password").await?;
    let staff = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let mut customers = Vec::new();
    for partner in [
        serde_json::json!({ "name": "Deniz Su", "kind": "customer", "email": "deniz@example.com" }),
        serde_json::json!({ "name": "Quiet Foods", "kind": "customer" }),
    ] {
        customers.push(
            xlarge_module_partners::actions::create(
                &handle,
                serde_json::from_value(partner).expect("a partner"),
            )
            .await?
            .id,
        );
    }
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let silent = customers.pop().expect("silent");
    let written = customers.pop().expect("written");
    Ok(World {
        db,
        handle,
        staff,
        written,
        silent,
    })
}

async fn following(world: &World, partner: &str) -> Result<Ctx> {
    let issued = actions::issue(
        &world.staff,
        serde_json::from_value(serde_json::json!({ "partner": partner })).expect("a partner"),
    )
    .await?;
    let opened = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": issued.secret_link })).expect("a link"),
    )
    .await?;
    let token = opened.session["token"]
        .as_str()
        .expect("a session")
        .to_string();
    Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await
}

async fn an_order(world: &World, partner: &str, confirm: bool) -> Result<String> {
    let order = orders::create(
        &world.staff,
        NewOrder {
            partner: partner.into(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.staff,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: Decimal::ONE,
            unit: None,
            unit_price: Some(Decimal::from(10)),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    if !confirm {
        return Ok(order.row.id);
    }
    let now = orders::get(&world.handle, &order.row.id).await?;
    let confirmed = orders::confirm(
        &world.staff,
        At {
            id: now.row.id.clone(),
            version: now.row.version,
        },
    )
    .await?;
    Ok(confirmed.row.code)
}

#[tokio::test]
async fn the_customer_sees_their_orders_and_their_addresses() -> Result<()> {
    let world = ready().await?;
    let code = an_order(&world, &world.written, true).await?;
    an_order(&world, &world.written, false).await?;
    an_order(&world, &world.silent, true).await?;
    let portal = following(&world, &world.written).await?;

    let err = account::orders(&world.staff)
        .await
        .expect_err("a member is not a customer");
    assert_eq!(err.code, "portal.only_for_a_customer");

    let orders = account::orders(&portal).await?;
    assert_eq!(
        orders.rows.len(),
        1,
        "a draft and another customer stay out"
    );
    assert_eq!(orders.rows[0].code, code);
    assert_eq!(orders.rows[0].state, "confirmed");
    assert_eq!(orders.rows[0].delivery_status, "none");
    assert_eq!(orders.rows[0].tracking, "");

    let depot = account::add_address(
        &portal,
        account::NewAddress {
            place: "delivery".into(),
            name: "Depot".into(),
            street: Some("Liman".into()),
            city: Some("Izmir".into()),
            zip: None,
            country: Some("TR".into()),
        },
    )
    .await?;
    let office = account::add_address(
        &portal,
        account::NewAddress {
            place: "invoice".into(),
            name: "Merkez".into(),
            street: Some("Ataturk".into()),
            city: Some("Izmir".into()),
            zip: None,
            country: Some("TR".into()),
        },
    )
    .await?;
    let listed = account::addresses(&portal).await?;
    assert_eq!(listed.rows.len(), 2);
    assert!(listed.rows.iter().all(|row| !row.preferred));

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/account.toml"))
        .expect("valid screen");
    for id in ["edit", "prefer"] {
        let form = screen
            .components
            .iter()
            .find(|c| c.id == id)
            .expect("screen control");
        let path = form.properties["when"].as_str().expect("visibility path");
        assert!(serde_json::json!({"addresses":[]}).pointer(path).is_none());
        assert!(
            serde_json::json!({"addresses":listed.rows})
                .pointer(path)
                .is_some()
        );
    }
    let pick = |id: &str, row: &account::PortalAddress| {
        let field = &screen
            .components
            .iter()
            .find(|c| c.id == id)
            .expect("screen control")
            .properties;
        assert_eq!(field["input"].as_str(), Some("choice"));
        assert_eq!(field["options_at"].as_str(), Some("/addresses"));
        let item = serde_json::json!(row);
        assert_eq!(
            item[field["show"].as_str().expect("display field")],
            row.name
        );
        serde_json::json!({(field["field"].as_str().expect("input name")): item[field["value"].as_str().expect("stored field")]})
    };
    let handler = |name: &str| {
        account::definitions()
            .into_iter()
            .find(|a| a.name == name)
            .expect("registered action")
            .handler
    };
    let chosen =
        handler("customer_portal.prefer_address")(portal.clone(), pick("prefer_id", &office))
            .await?;
    assert_eq!(chosen["preferred"], true);
    let listed = account::addresses(&portal).await?;
    let depot_row = listed
        .rows
        .iter()
        .find(|row| row.id == depot.id)
        .expect("depot");
    let office_row = listed
        .rows
        .iter()
        .find(|row| row.id == office.id)
        .expect("office");
    assert!(!depot_row.preferred);
    assert!(office_row.preferred);

    assert!(!screen.components.iter().any(|c| c.id == "edit_version"));
    let mut change = pick("edit_id", depot_row);
    change["name"] = "Depot".into();
    change["street"] = "Rihtim".into();
    let save = handler("customer_portal.edit_address");
    let changed = save(portal.clone(), change.clone()).await?;
    assert_eq!(changed["street"], "Rihtim");
    assert_eq!(
        save(portal.clone(), change).await.unwrap_err().code,
        "partners.stale"
    );

    let theirs = xlarge_module_partners::published::add_place(
        &world.handle,
        &world.silent,
        NewPlace {
            place: "delivery".into(),
            name: "Theirs".into(),
            ..NewPlace::default()
        },
    )
    .await?;
    let err = account::edit_address(
        &portal,
        account::AddressChange {
            id: theirs.id,
            version: theirs.version,
            name: Some("Taken".into()),
            street: None,
            city: None,
            zip: None,
            country: None,
        },
    )
    .await
    .expect_err("another customer's address");
    assert_eq!(err.code, "customer_portal.not_your_address");
    Ok(())
}

async fn machine(world: &World) -> Result<Ctx> {
    Ctx::system(&world.db, &Store::in_memory(), "acme").await
}

/// The mails a sign-up queued for one address, newest last.
async fn sign_up_mails(world: &World, address: &str) -> Result<Vec<String>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE body FROM mail
             WHERE kind = 'customer_portal.sign_up' AND address = $address
             ORDER BY created_at ASC",
        )
        .bind(("address", address.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn token_in(body: &str) -> String {
    let at = body
        .find("/account/sign-up/confirm?t=")
        .expect("a confirm link in the mail");
    body[at + "/account/sign-up/confirm?t=".len()..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

async fn links_of(world: &World) -> Result<usize> {
    Ok(actions::links(&world.handle, Page::default())
        .await?
        .rows
        .len())
}

#[tokio::test]
async fn signing_up_keeps_the_tick_and_the_path_and_opens_a_link() -> Result<()> {
    let world = ready().await?;
    let machine = machine(&world).await?;
    let base = "https://acme.example";
    let page = account::sign_up_page("en", Some("customer_portal.consent"));
    assert!(page.contains("href=\"/privacy\""));
    assert!(page.contains("name=\"accepted\""));
    assert!(page.contains("Tick the box that links to the privacy page."));
    assert!(!page.to_lowercase().contains("kvkk"));
    assert!(!page.contains("6698"));

    let err = account::ask_sign_up(&machine, "Ada", "ada@example.com", "", base, "en")
        .await
        .expect_err("the box was not ticked");
    assert_eq!(err.code, "customer_portal.consent");
    let err = account::ask_sign_up(&machine, "Ada", "not-an-email", "yes", base, "en")
        .await
        .expect_err("not an address");
    assert_eq!(err.code, "field.not_an_email");
    assert!(sign_up_mails(&world, "ada@example.com").await?.is_empty());

    // Asking makes no partner and no link: only a mail to the address.
    let before = links_of(&world).await?;
    account::ask_sign_up(&machine, "Ada", "ada@example.com", "yes", base, "en").await?;
    assert!(
        xlarge_module_partners::published::id_for_email(&world.handle, "ada@example.com")
            .await?
            .is_none(),
        "no partner before the address is proved"
    );
    assert_eq!(links_of(&world).await?, before, "no link before the proof");
    let mails = sign_up_mails(&world, "ada@example.com").await?;
    assert_eq!(mails.len(), 1);
    assert!(
        mails[0].contains("https://acme.example/account/sign-up/confirm?t="),
        "{}",
        mails[0]
    );
    let token = token_in(&mails[0]);
    assert!(token.len() >= 32, "{token}");

    let err = account::confirm_sign_up(&machine, "not-the-token")
        .await
        .expect_err("a guessed token");
    assert_eq!(err.code, "customer_portal.sign_up.expired");

    let issued = account::confirm_sign_up(&machine, &token).await?;
    let opened = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": issued.secret_link })).expect("a link"),
    )
    .await?;
    assert_eq!(opened.partner, issued.partner);
    assert_eq!(
        xlarge_module_partners::published::id_for_email(&world.handle, "ada@example.com")
            .await?
            .as_deref(),
        Some(issued.partner.as_str())
    );

    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE privacy_path FROM portal_consent
             WHERE partner = type::record('partner', $partner)",
        )
        .bind(("partner", issued.partner.clone()))
        .await
        .map_err(AppError::from)?;
    let paths: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(paths, vec!["/privacy".to_string()]);

    let links = actions::links(&world.handle, Page::default()).await?;
    let row = links
        .rows
        .iter()
        .find(|row| row.partner == issued.partner)
        .expect("the link");
    assert_eq!(row.issued_by, None);

    let done = account::sign_up_done("en", &issued.secret_link);
    assert!(done.contains(&issued.secret_link));

    // The mailed link is spent once used.
    let err = account::confirm_sign_up(&machine, &token)
        .await
        .expect_err("a spent token");
    assert_eq!(err.code, "customer_portal.sign_up.expired");
    Ok(())
}

/// A stranger typing an address already on file is answered as for a new
/// one, and nothing is made or mailed for it.
#[tokio::test]
async fn signing_up_with_an_address_on_file_says_nothing_and_makes_nothing() -> Result<()> {
    let world = ready().await?;
    let machine = machine(&world).await?;
    let base = "https://acme.example";
    let before = links_of(&world).await?;

    let known =
        account::ask_sign_up(&machine, "Deniz", "deniz@example.com", "yes", base, "en").await;
    let unknown = account::ask_sign_up(&machine, "Ece", "ece@example.com", "yes", base, "en").await;
    assert_eq!(known.is_ok(), unknown.is_ok(), "{known:?} / {unknown:?}");
    known?;
    unknown?;
    assert!(sign_up_mails(&world, "deniz@example.com").await?.is_empty());
    assert_eq!(sign_up_mails(&world, "ece@example.com").await?.len(), 1);
    assert_eq!(links_of(&world).await?, before);
    assert_eq!(
        xlarge_module_partners::published::id_for_email(&world.handle, "deniz@example.com")
            .await?
            .as_deref(),
        Some(world.written.as_str()),
        "the customer on file is untouched"
    );

    // The address joined the file between the ask and the proof: the mailed
    // link makes no second partner.
    let token = token_in(&sign_up_mails(&world, "ece@example.com").await?[0]);
    xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(
            serde_json::json!({ "name": "Ece", "kind": "customer", "email": "ece@example.com" }),
        )
        .expect("a partner"),
    )
    .await?;
    let err = account::confirm_sign_up(&machine, &token)
        .await
        .expect_err("the address is on file now");
    assert_eq!(err.code, "customer_portal.sign_up.expired");
    assert_eq!(links_of(&world).await?, before);
    Ok(())
}

/// One address is mailed a sign-up link once a day, whoever asks. The second
/// ask is answered as the first and keeps no second row; a day later it mails
/// again. An address on file still mails nothing.
#[tokio::test]
async fn a_sign_up_mail_goes_to_an_address_once_a_day_whoever_asks() -> Result<()> {
    let world = ready().await?;
    let machine = machine(&world).await?;
    let base = "https://acme.example";

    account::ask_sign_up(&machine, "Ada", "Ada@Example.com", "yes", base, "en").await?;
    account::ask_sign_up(&machine, "Ada", "ada@example.com", "yes", base, "en").await?;
    assert_eq!(
        sign_up_mails(&world, "Ada@Example.com").await?.len()
            + sign_up_mails(&world, "ada@example.com").await?.len(),
        1,
        "one address, one mail a day, whatever its case"
    );
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE id FROM portal_sign_up")
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(waiting.len(), 1, "the second ask keeps no second row");

    world
        .handle
        .conn()
        .query("UPDATE portal_sign_up_mailed SET at = time::now() - 1d - 1m")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    account::ask_sign_up(&machine, "Ada", "ada@example.com", "yes", base, "en").await?;
    assert_eq!(
        sign_up_mails(&world, "Ada@Example.com").await?.len()
            + sign_up_mails(&world, "ada@example.com").await?.len(),
        2,
        "a day later mails again"
    );
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE id FROM portal_sign_up_mailed")
        .await
        .map_err(AppError::from)?;
    let mailed: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(mailed.len(), 1, "the old row is swept by the next ask");

    account::ask_sign_up(&machine, "Deniz", "deniz@example.com", "yes", base, "en").await?;
    assert!(
        sign_up_mails(&world, "deniz@example.com").await?.is_empty(),
        "an address on file mails nothing"
    );
    Ok(())
}

/// A mailed link lives a day.
#[tokio::test]
async fn a_sign_up_link_past_its_day_opens_nothing() -> Result<()> {
    let world = ready().await?;
    let machine = machine(&world).await?;
    account::ask_sign_up(
        &machine,
        "Ada",
        "ada@example.com",
        "yes",
        "https://acme.example",
        "en",
    )
    .await?;
    let token = token_in(&sign_up_mails(&world, "ada@example.com").await?[0]);
    world
        .handle
        .conn()
        .query("UPDATE portal_sign_up SET expires_at = time::now() - 1m")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let err = account::confirm_sign_up(&machine, &token)
        .await
        .expect_err("past its day");
    assert_eq!(err.code, "customer_portal.sign_up.expired");
    assert!(
        xlarge_module_partners::published::id_for_email(&world.handle, "ada@example.com")
            .await?
            .is_none()
    );
    Ok(())
}
