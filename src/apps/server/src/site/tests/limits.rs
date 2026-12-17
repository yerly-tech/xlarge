//! What one stranger may ask of a public site.

use super::*;

use axum::extract::ConnectInfo;

/// A minute small enough to reach in a test: six asks, then a refusal.
fn tight() -> xlarge_door::Limits {
    xlarge_door::Limits {
        ordinary_per_minute: 3,
        burst: 2,
        ..xlarge_door::Limits::testing()
    }
}

/// The app with the site gate in front, as `http::router` puts it, and the
/// site guarded with these limits.
fn gated(api: Api, limits: &xlarge_door::Limits) -> Router {
    let site = limited(api.clone(), limits);
    Router::new()
        .fallback(|| async { "the app" })
        .layer(axum::middleware::from_fn_with_state(
            Gate { api, site },
            only_the_site,
        ))
}

/// The site API with the clock stopped inside one written minute: a loaded
/// machine must not carry the asks of a test across a minute boundary and
/// start its count again.
async fn site_api() -> Api {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database")
        .with_clock(
            xlarge_platform::clock::Clock::fixed("2026-11-14T10:00:30Z")
                .expect("a written instant"),
        );
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    )
}

/// One request to the site from this address, straight from the visitor:
/// no proxy stands in front in these tests.
async fn visit(app: &Router, method: &str, path: &str, from: &str) -> u16 {
    let peer: std::net::SocketAddr = format!("{from}:40000").parse().expect("an address");
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "acme.sites.test")
        .extension(ConnectInfo(peer));
    let body = if method == "POST" {
        request = request.header("content-type", "application/x-www-form-urlencoded");
        Body::from("sku=PAPER&qty=1")
    } else {
        Body::empty()
    };
    app.clone()
        .oneshot(request.body(body).expect("a request"))
        .await
        .expect("a response")
        .status()
        .as_u16()
}

/// A site's routes are counted per caller, by the address the door trusts:
/// past the minute one stranger is refused and another is served. The site's
/// typeface is the same file for everybody and is not what runs out.
#[tokio::test]
async fn one_stranger_flooding_a_site_is_refused_and_another_is_served() {
    let app = gated(site_api().await, &tight());
    let flooding = "203.0.113.5";
    for at in 0..(tight().ordinary_per_minute * tight().burst) {
        let status = visit(&app, "GET", "/no-such-page", flooding).await;
        assert_ne!(status, 429, "ask {at} is inside the minute");
    }
    assert_eq!(visit(&app, "GET", "/no-such-page", flooding).await, 429);
    assert_eq!(
        visit(&app, "POST", "/newsletter/subscribe", flooding).await,
        429,
        "a form is counted with the pages"
    );
    assert_ne!(
        visit(&app, "GET", "/no-such-page", "198.51.100.7").await,
        429,
        "another visitor has a minute of their own"
    );
    assert_eq!(
        visit(&app, "GET", "/fonts/site.woff2", flooding).await,
        200,
        "the typeface is the same file for everybody"
    );
}

/// A restaurant full of guests behind its one address, each opening a
/// table's menu, its typeface and ordering three times at once, is served
/// under the owner's numbers.
#[tokio::test]
async fn a_restaurant_full_of_guests_behind_one_address_is_served() {
    let app = gated(site_api().await, &xlarge_door::Limits::default());
    let restaurant = "203.0.113.40";
    for guest in 0..60 {
        let table = format!("/menu/{}", xlarge_platform::ids::new_id());
        assert_ne!(
            visit(&app, "GET", &table, restaurant).await,
            429,
            "guest {guest}"
        );
        assert_ne!(
            visit(&app, "GET", "/fonts/site.woff2", restaurant).await,
            429,
            "guest {guest}"
        );
        for order in 0..3 {
            assert_ne!(
                visit(&app, "POST", &table, restaurant).await,
                429,
                "guest {guest}, order {order}"
            );
        }
    }
}

/// Two guests at one table behind two addresses each have the table's
/// minute: the menu counts the caller's own address, not one shared by every
/// visitor.
#[tokio::test]
async fn two_guests_at_one_table_each_have_their_own_minute() {
    let _menu_count = MENU_ASKS_LOCK.lock().await;
    let app = gated(site_api().await, &xlarge_door::Limits::default());
    let table = format!("/menu/{}", xlarge_platform::ids::new_id());
    for at in 0..MENU_PER_MINUTE {
        assert_ne!(
            visit(&app, "GET", &table, "192.0.2.10").await,
            429,
            "ask {at}"
        );
    }
    assert_eq!(visit(&app, "GET", &table, "192.0.2.10").await, 429);
    assert_ne!(
        visit(&app, "GET", &table, "192.0.2.11").await,
        429,
        "the other guest's minute is their own"
    );
}

/// The menu's count is bounded: a flood of made-up tables in one minute
/// does not make the count itself what runs the server out of memory.
#[tokio::test]
async fn the_menu_count_stays_bounded() {
    let _menu_count = MENU_ASKS_LOCK.lock().await;
    let now = chrono::Utc::now().timestamp();
    for _ in 0..(MOST_MENU_ASKS + 50) {
        let _ = menu_allowed(format!("flood:{}", xlarge_platform::ids::new_id()), now).await;
    }
    assert!(
        menu_asks_held().await <= MOST_MENU_ASKS,
        "{} held",
        menu_asks_held().await
    );
}
