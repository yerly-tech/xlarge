//! Spec 197: cookies, favicon, head code, redirects, visitors, a compare-at
//! price, and checkout as four pages. No outside tracker.

use xlarge_module_website::actions;
use xlarge_module_website::draw::{self, CheckoutLine, CheckoutPage};
use xlarge_module_website::model::{
    MenuItem, MenuSave, NewPage, PageChange, ShopListing, ShownPrice, SiteChange,
};
use xlarge_module_website::parity;
use xlarge_module_website::published;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::site_host::Hosts;

async fn ready() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    xlarge_platform::tenant::migrate(&db).await?;
    let tenant = TenantId::parse("acme")?;
    let handle = db.tenant(&tenant).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;
    Ok((db, handle))
}

fn listing() -> ShopListing {
    ShopListing {
        id: "listing".into(),
        product: "product".into(),
        sku: "FLASK".into(),
        name: "Glass flask".into(),
        slug: "flask".into(),
        description: None,
        images: vec![],
        category: None,
        category_name: None,
        published: true,
        seo_title: None,
        seo_description: None,
        canonical: None,
        archived: false,
        version: 1,
        price_kurus: Some(1500),
        ribbon: None,
        content_qty: None,
        compare_kurus: Some(2500),
    }
}

fn cart(step: Option<&str>, extras: &[&str]) -> CheckoutPage {
    CheckoutPage {
        lines: vec![CheckoutLine {
            name: "Flask".into(),
            qty: 1,
            line_kurus: 1500,
        }],
        goods_kurus: 1500,
        delivery_kurus: None,
        discount_kurus: 0,
        total_kurus: 1500,
        tender: xlarge_module_website::tender::Tender::lira(),
        coupon: None,
        coupon_notice: None,
        can_redeem: true,
        can_pay: true,
        distance_href: None,
        preliminary_href: None,
        terms_href: None,
        methods: vec![("ship".into(), "Courier".into())],
        notice: None,
        page_url: None,
        order: None,
        step: step.map(str::to_string),
        extras: extras.iter().map(|key| (*key).to_string()).collect(),
    }
}

#[test]
fn head_code_cannot_carry_a_tracker() {
    assert!(parity::safe_snippet("<script src=\"https://evil.test/a.js\"></script>").is_err());
    assert!(parity::safe_snippet("<img onload=\"steal()\">").is_err());
    assert!(parity::safe_snippet("<a href=\"javascript:alert(1)\">x</a>").is_err());
    assert!(parity::safe_snippet("<iframe src=\"/x\"></iframe>").is_err());
    assert!(parity::safe_snippet("https://fonts.example/a.css").is_err());
    assert!(
        parity::safe_snippet("<img src=x o&#110;error=alert(1)>").is_err(),
        "a character reference is still an event handler"
    );
    assert!(
        parity::safe_snippet("<img src=\"//evil.example/a.png\">").is_err(),
        "a protocol-relative address is still an outside picture"
    );
    assert!(
        parity::safe_snippet("<img src=\"&#47;&#47;evil.example/a.png\">").is_err(),
        "an encoded protocol-relative address is still outside"
    );
    assert_eq!(
        parity::safe_snippet("<p>Hello <a href=\"/privacy\">privacy</a></p>")
            .expect("a site path")
            .as_deref(),
        Some("<p>Hello <a href=\"/privacy\">privacy</a></p>")
    );
    assert_eq!(
        parity::safe_snippet("  <meta name=\"theme-color\" content=\"#fff\">  ")
            .expect("safe")
            .as_deref(),
        Some("<meta name=\"theme-color\" content=\"#fff\">")
    );
    assert!(parity::favicon_path("https://cdn.test/icon.png").is_err());
    assert_eq!(
        parity::favicon_path("/icon.png")
            .expect("a path")
            .as_deref(),
        Some("/icon.png")
    );
    assert_eq!(parity::redirect_status(0, false).expect("302"), 302);
    assert!(parity::redirect_status(307, true).is_err());
}

#[test]
fn a_higher_compare_price_is_struck_through_and_each_step_is_one_page() {
    let html = draw::shop_list(
        "default",
        "en",
        &[listing()],
        &[],
        &[Some(ShownPrice {
            kurus: 1500,
            from: false,
            compare: Some(2500),
        })],
        &[],
    );
    assert!(html.contains("<s>25.00 TRY</s>"), "{html}");
    assert!(html.contains("15.00 TRY"), "{html}");

    let same = draw::shop_list(
        "default",
        "en",
        &[listing()],
        &[],
        &[Some(ShownPrice {
            kurus: 1500,
            from: false,
            compare: Some(1500),
        })],
        &[],
    );
    assert!(!same.contains("<s>"), "{same}");

    let whole = draw::checkout("default", "en", &cart(None, &[]));
    assert!(whole.contains("action=\"/shop/cart\""), "{whole}");
    assert!(whole.contains("name=\"provider\""), "{whole}");

    let address = draw::checkout("default", "en", &cart(Some("address"), &["phone"]));
    assert!(
        address.contains("action=\"/shop/checkout/address\""),
        "{address}"
    );
    assert!(address.contains("name=\"extra_phone\""), "{address}");
    assert!(!address.contains("name=\"provider\""), "{address}");

    let delivery = draw::checkout("default", "en", &cart(Some("delivery"), &[]));
    assert!(delivery.contains("name=\"method\""), "{delivery}");
    assert!(!delivery.contains("name=\"address_line\""), "{delivery}");

    let payment = draw::checkout("default", "en", &cart(Some("payment"), &[]));
    assert!(payment.contains("name=\"provider\""), "{payment}");
    assert!(!payment.contains("name=\"email\""), "{payment}");

    let review = draw::checkout("default", "en", &cart(Some("review"), &[]));
    assert!(review.contains("name=\"email\""), "{review}");
    assert!(review.contains("Flask"), "{review}");
}

#[tokio::test]
async fn a_choice_a_redirect_a_visitor_and_a_hidden_page_are_kept() -> Result<()> {
    let (db, handle) = ready().await?;
    let tenant = TenantId::parse("acme")?;
    actions::save_site(
        &Hosts::on(&db, &tenant).await?,
        &handle,
        SiteChange {
            title: "Acme".into(),
            cookies_bar: Some(true),
            favicon: Some(Some("/icon.png".into())),
            head_code: Some(Some("<meta name=\"theme-color\" content=\"#fff\">".into())),
            ..SiteChange::default()
        },
    )
    .await?;
    let refused = actions::save_site(
        &Hosts::on(&db, &tenant).await?,
        &handle,
        SiteChange {
            version: Some(1),
            title: "Acme".into(),
            head_code: Some(Some("<script>bad()</script>".into())),
            ..SiteChange::default()
        },
    )
    .await;
    assert_eq!(refused.expect_err("a script").code, "website.bad_code");

    let secret = actions::create(
        &handle,
        NewPage {
            slug: "secret".into(),
            title: "Secret".into(),
        },
    )
    .await?;
    actions::update(
        &handle,
        &secret.id,
        PageChange {
            version: secret.version,
            published: Some(true),
            noindex: Some(true),
            ..PageChange::default()
        },
    )
    .await?;
    let paths = published::paths(&handle).await?;
    assert!(!paths.iter().any(|path| path == "/secret"));
    let quiet = published::quiet_paths(&handle).await?;
    assert!(quiet.iter().any(|path| path == "/secret"));
    let robots = published::robots_ruled(&paths, &quiet);
    assert!(robots.contains("Disallow: /secret\n"), "{robots}");

    actions::save_menu(
        &handle,
        MenuSave {
            items: vec![MenuItem {
                label: "Shop".into(),
                path: "/shop".into(),
                new_window: true,
                mega: true,
            }],
        },
    )
    .await?;
    let menu = actions::menu(&handle).await?;
    assert!(menu[0].new_window && menu[0].mega);

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/redirects.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let form = control("remove");
    let field = control("remove_path");
    assert_eq!(form["submit"], "website.remove_redirect");
    let path = form["when"].as_str().expect("visibility");
    let page = xlarge_platform::page::Page::default();
    assert!(
        serde_json::json!({"redirects":parity::list_redirects(&handle,&page).await?.rows})
            .pointer(path)
            .is_none()
    );
    let saved = parity::add_redirect(
        &handle,
        parity::RedirectInput {
            from_path: "/old".into(),
            to_path: "/shop".into(),
            status: 308,
            permanent: None,
        },
    )
    .await?;
    assert_eq!(saved.status, 308);
    assert!(saved.permanent);
    let missing = parity::add_redirect(
        &handle,
        parity::RedirectInput {
            from_path: "/gone".into(),
            to_path: "/shop".into(),
            status: 404,
            permanent: None,
        },
    )
    .await?;
    assert_eq!(missing.status, 404);
    assert!(!missing.permanent);
    let hop = published::redirect_of(&handle, "/gone").await?;
    assert_eq!(hop.expect("404").status, 404);
    let data = serde_json::json!({"redirects":parity::list_redirects(&handle,&page).await?.rows});
    assert!(data.pointer(path).is_some());
    let rows = data
        .pointer(field["options_at"].as_str().expect("list"))
        .and_then(|v| v.as_array())
        .expect("paths");
    let old = rows.iter().find(|v| v["fromPath"] == "/old").expect("old");
    let sent = serde_json::json!({(field["field"].as_str().expect("field")):old[field["value"].as_str().expect("source path")]});
    parity::remove_redirect(&handle, serde_json::from_value(sent).expect("chosen path")).await?;
    assert!(published::redirect_of(&handle, "/old").await?.is_none());
    assert!(published::redirect_of(&handle, "/gone").await?.is_some());

    let (token, _) = parity::fresh_visit();
    parity::record_choice(&handle, &token, true, false).await?;
    let choice = parity::choice_of(&handle, &token).await?.expect("a choice");
    assert!(choice.necessary && choice.statistics && !choice.marketing);
    parity::note_visit(&handle, &token, "/shop", Some("TR")).await?;
    parity::note_visit(&handle, &token, "/secret", None).await?;
    let people = parity::list_visitors(&handle, &xlarge_platform::page::Page::default()).await?;
    assert_eq!(people.rows.len(), 1);
    assert_eq!(people.rows[0].country.as_deref(), Some("TR"));
    assert!(
        people.rows[0].pages.contains("/shop"),
        "{}",
        people.rows[0].pages
    );
    assert!(people.rows[0].pages.contains("/secret"));

    parity::set_extra(
        &handle,
        parity::ExtraSave {
            key: "phone".into(),
            on: true,
        },
    )
    .await?;
    assert_eq!(
        parity::asked_extras(&handle).await?,
        vec!["phone".to_string()]
    );

    let bits = parity::chrome(&handle).await?;
    assert!(bits.cookies);
    assert_eq!(bits.favicon.as_deref(), Some("/icon.png"));
    let shown = published::shown(&handle, "/secret")
        .await?
        .expect("readable");
    assert!(shown.page.noindex);
    let html = draw::page_chrome(
        &shown,
        "en",
        None,
        Some(&parity::SiteChrome {
            favicon: bits.favicon.as_deref(),
            head: bits.head.as_deref(),
            footer: bits.footer.as_deref(),
            cookies: bits.cookies,
            menu: &bits.menu,
        }),
    );
    assert!(
        html.contains("name=\"robots\" content=\"noindex\""),
        "{html}"
    );
    assert!(html.contains("rel=\"icon\" href=\"/icon.png\""), "{html}");
    assert!(html.contains("action=\"/cookies\""), "{html}");
    assert!(html.contains("target=\"_blank\""), "{html}");
    assert!(!html.contains("<script"), "{html}");
    assert!(!html.contains("https://"), "{html}");
    Ok(())
}
