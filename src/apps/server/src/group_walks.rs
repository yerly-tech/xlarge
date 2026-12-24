//! A group of workspaces walked through the server (spec 083): formed and
//! asked from the head, agreed from the member, and the group's figures equal
//! to what each member's own screens say for the same period, in the head's
//! currency; a member whose owner is somebody else refuses them whole, a
//! member whose currency has no rate at the head is left out of the total and
//! said, and a member leaves by its owner's word.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::db::TenantId;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::NewTenant;

use crate::walk_helpers::{Fixture, ready};

async fn ask(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = ask(fixture, token, action, context).await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// Ten kilograms received at 100 each: stock worth 1000 in the head.
async fn stock_worth_a_thousand(fixture: &Fixture, owner: &str) {
    fixture
        .db
        .tenant(&fixture.tenant)
        .await
        .expect("a handle")
        .conn()
        .query("DELETE approval_policy WHERE subject = 'purchase.order'")
        .await
        .and_then(|response| response.check())
        .expect("the tier put away");
    call(
        fixture,
        owner,
        "products.create",
        json!({ "sku": "PAPER", "name": "Filter paper", "unit": "KG" }),
    )
    .await;
    let supplier = call(
        fixture,
        owner,
        "partners.create",
        json!({ "name": "Reagent Co", "kind": "supplier" }),
    )
    .await["id"]
        .clone();
    let order = call(
        fixture,
        owner,
        "purchase.create_order",
        json!({ "partner": supplier }),
    )
    .await;
    let line = call(
        fixture,
        owner,
        "purchase.add_line",
        json!({ "id": order["id"], "product": "PAPER", "qty": "10",
                "unitPrice": "100", "vatCode": "KDV20A" }),
    )
    .await;
    let now = call(
        fixture,
        owner,
        "purchase.order",
        json!({ "id": order["id"] }),
    )
    .await;
    call(
        fixture,
        owner,
        "purchase.submit",
        json!({ "id": order["id"], "version": now["version"] }),
    )
    .await;
    call(
        fixture,
        owner,
        "purchase.receive",
        json!({ "id": line["id"], "qty": "10", "place": "STOCK" }),
    )
    .await;
}

fn number(value: &Value) -> rust_decimal::Decimal {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
        .parse()
        .unwrap_or_default()
}

#[tokio::test]
async fn a_group_reads_its_members_together_and_only_their_owner_reads_it() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins_as("manager@example.com", Role::Manager).await;
    stock_worth_a_thousand(&fixture, &owner).await;

    // Another workspace on this server, in euros, owned by somebody else.
    crate::provision_as(
        &fixture.db,
        NewTenant {
            key: "beta".into(),
            name: "Beta".into(),
            timezone: None,
            base_currency: Some("EUR".into()),
            state: None,
        },
        Some("manufacturing"),
        None,
    )
    .await
    .expect("a second workspace");
    let beta = fixture
        .db
        .tenant(&TenantId::parse("beta").expect("a key"))
        .await
        .expect("its handle");
    identity::create_user(
        &beta,
        NewUser {
            email: "other@example.com".into(),
            name: "Other".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("its owner");

    // A manager neither sees nor makes a group.
    let (status, _) = ask(&fixture, &manager, "workspace.group", json!({})).await;
    assert_eq!(status, 403);

    let none = call(&fixture, &owner, "workspace.group", json!({})).await;
    assert_eq!(none["state"], "none", "{none}");
    call(
        &fixture,
        &owner,
        "workspace.group_form",
        json!({ "name": "Holding" }),
    )
    .await;
    let asked = call(
        &fixture,
        &owner,
        "workspace.group_ask",
        json!({ "workspace": "beta" }),
    )
    .await;
    assert_eq!(asked["members"][1]["state"], "asked", "{asked}");

    // Asked, not yet in: the figures are the head's alone.
    let period = json!({ "period": "this_month" });
    let figures = call(&fixture, &owner, "workspace.group_figures", period.clone()).await;
    assert_eq!(
        figures["members"].as_array().map(Vec::len),
        Some(1),
        "{figures}"
    );

    // Beta's owner agrees, from inside beta.
    let platform = fixture.db.platform().await.expect("the platform");
    xlarge_platform::group::agree(&platform, "beta", fixture.db.clock().now())
        .await
        .expect("agreed");
    // Beta is not this person's: the figures are refused whole.
    let (status, refused) = ask(&fixture, &owner, "workspace.group_figures", period.clone()).await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "group.not_yours");

    // Once this person owns beta too, they read both.
    identity::create_user(
        &beta,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("the same owner");
    let figures = call(&fixture, &owner, "workspace.group_figures", period.clone()).await;
    let members = figures["members"].as_array().expect("members");
    assert_eq!(members.len(), 2, "{figures}");
    // The head's row is what its own screens say for the same period.
    let own_stock = call(&fixture, &owner, "stock.overview", period.clone()).await;
    let own_books = call(&fixture, &owner, "accounting.overview", period.clone()).await;
    let head = &members[0];
    assert_eq!(
        number(&head["stock"]),
        number(&own_stock["value"]),
        "{figures}"
    );
    assert_eq!(
        number(&head["revenue"]),
        number(&own_books["revenue"]),
        "{figures}"
    );
    assert_eq!(
        number(&head["owed"]),
        number(&own_books["owed"]),
        "{figures}"
    );
    assert_eq!(number(&head["stock"]), rust_decimal::Decimal::from(1000));
    // Beta's euros have no rate at the head: said, and left out of the total.
    assert_eq!(figures["hasUnrated"], true, "{figures}");
    assert_eq!(members[1]["rated"], false, "{figures}");
    assert_eq!(number(&figures["total"]["stock"]), number(&head["stock"]));
    assert_eq!(figures["currency"], "TRY");

    // Beta leaves by its owner's word.
    xlarge_platform::group::leave(&platform, "beta")
        .await
        .expect("left");
    let figures = call(&fixture, &owner, "workspace.group_figures", period).await;
    assert_eq!(
        figures["members"].as_array().map(Vec::len),
        Some(1),
        "{figures}"
    );
    let ended = call(&fixture, &owner, "workspace.group_end", json!({})).await;
    assert_eq!(ended["state"], "none", "{ended}");
}

/// A dollar member's stock worth 1000 at a rate of 0.023457 is 23.457 in the
/// head's currency: the figures and the total are at the places that currency
/// has, whatever the member's has.
#[tokio::test]
async fn the_group_s_figures_are_at_the_places_of_the_head_s_currency() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    stock_worth_a_thousand(&fixture, &owner).await;
    crate::provision_as(
        &fixture.db,
        NewTenant {
            key: "head".into(),
            name: "Head".into(),
            timezone: None,
            base_currency: Some("JPY".into()),
            state: None,
        },
        Some("manufacturing"),
        None,
    )
    .await
    .expect("the head");
    let head = fixture
        .db
        .tenant(&TenantId::parse("head").expect("a key"))
        .await
        .expect("its handle");
    identity::create_user(
        &head,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("the same owner");
    let platform = fixture.db.platform().await.expect("the platform");
    let now = fixture.db.clock().now();
    let member = fixture.tenant.as_str();
    xlarge_platform::group::form(&platform, "head", "Holding", now)
        .await
        .expect("formed");
    xlarge_platform::group::ask(&platform, "head", member, now)
        .await
        .expect("asked");
    xlarge_platform::group::agree(&platform, member, now)
        .await
        .expect("agreed");
    let becomes = async |tenant: &str, currency: &str| {
        platform
            .conn()
            .query(
                "UPDATE type::record('tenant', $tenant) SET base_currency = $currency, version += 1",
            )
            .bind(("tenant", tenant.to_string()))
            .bind(("currency", currency.to_string()))
            .await
            .and_then(|response| response.check())
            .expect("the currency changed");
    };
    becomes(member, "USD").await;

    let registry = crate::modules::registry().expect("a registry");
    for (currency, stock) in [("JPY", "23"), ("KWD", "23.457"), ("TRY", "23.46")] {
        becomes("head", currency).await;
        let grant = identity::sign_in(&head, "owner@example.com", "a long enough password")
            .await
            .expect("signed in");
        let ctx = xlarge_platform::context::Ctx::open(
            &fixture.db,
            &xlarge_platform::files::Store::in_memory(),
            "head",
            &grant.token,
        )
        .await
        .expect("the head's session");
        registry
            .call(
                &ctx,
                "currency.set_rate",
                json!({ "currency": "USD", "day": ctx.today().to_string(), "rate": "0.023457" }),
            )
            .await
            .expect("a rate");
        let figures = registry
            .call(
                &ctx,
                "workspace.group_figures",
                json!({ "period": "this_month" }),
            )
            .await
            .expect("the figures");
        assert_eq!(figures["currency"], currency, "{figures}");
        let of_member = figures["members"]
            .as_array()
            .expect("members")
            .iter()
            .find(|one| one["id"] == member)
            .expect("the member");
        assert_eq!(of_member["currency"], "USD", "{figures}");
        assert_eq!(of_member["stock"], stock, "{figures}");
        assert_eq!(figures["total"]["stock"], stock, "{figures}");
        // The browser writes the same figures, at places it is told here.
        let shell = registry
            .call(&ctx, "shell.describe", json!({}))
            .await
            .expect("the shell");
        let places = &shell["currencyPlaces"];
        assert_eq!(places["JPY"], 0, "{places}");
        assert_eq!(places["KWD"], 3, "{places}");
        assert_eq!(places["TRY"], serde_json::Value::Null, "{places}");
    }
}
