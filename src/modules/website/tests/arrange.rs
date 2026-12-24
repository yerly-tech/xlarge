//! The catalogue is a grid or a list, sorted, and the choice stays in the
//! address (spec 191). The search itself stays in address order.

use xlarge_module_website::draw::{self, CataloguePage};
use xlarge_module_website::model::{ShopListing, ShownPrice};
use xlarge_module_website::shop;

fn item(id: &str, name: &str, slug: &str) -> ShopListing {
    ShopListing {
        id: id.into(),
        product: "product".into(),
        sku: slug.into(),
        name: name.into(),
        slug: slug.into(),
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
        price_kurus: None,
        ribbon: None,
        content_qty: None,
        compare_kurus: None,
    }
}

#[test]
fn the_address_keeps_the_view_and_the_sort() {
    assert_eq!(shop::catalogue_choice(""), ("list", "name"));
    assert_eq!(
        shop::catalogue_choice("view=grid&sort=price_asc"),
        ("grid", "price_asc")
    );
    assert_eq!(
        shop::catalogue_choice("view=nope&sort=sideways"),
        ("list", "name")
    );
    assert_eq!(shop::catalogue_href("/shop", &[], "list", "name"), "/shop");
    assert_eq!(
        shop::catalogue_href("/shop", &["zz".into()], "grid", "price_asc"),
        "/shop?a=zz&view=grid&sort=price_asc"
    );
    assert_eq!(
        shop::with_choice("/shop/category/glass", "grid", "newest"),
        "/shop/category/glass?view=grid&sort=newest"
    );
    assert_eq!(
        shop::with_choice("/shop?a=aa", "list", "name"),
        "/shop?a=aa"
    );

    let rows = vec![
        item("01ARZ3NDEKTSV4RRFFQ69G5FA1", "Beaker", "beaker"),
        item("01ARZ3NDEKTSV4RRFFQ69G5FA2", "Flask", "flask"),
        item("01ARZ3NDEKTSV4RRFFQ69G5FA3", "Cup", "cup"),
    ];
    let prices = vec![
        Some(ShownPrice {
            kurus: 3000,
            from: false,
            compare: None,
        }),
        None,
        Some(ShownPrice {
            kurus: 1000,
            from: false,
            compare: None,
        }),
    ];
    let (by_name, _) = shop::order_catalogue(rows.clone(), prices.clone(), "name");
    assert_eq!(
        by_name
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["Beaker", "Cup", "Flask"]
    );
    let (low, low_prices) = shop::order_catalogue(rows.clone(), prices.clone(), "price_asc");
    assert_eq!(low[0].name, "Cup");
    assert_eq!(low[1].name, "Beaker");
    assert_eq!(low[2].name, "Flask");
    assert!(low_prices[2].is_none());
    let (high, _) = shop::order_catalogue(rows.clone(), prices.clone(), "price_desc");
    assert_eq!(high[0].name, "Beaker");
    assert_eq!(high[2].name, "Flask");
    let (newest, _) = shop::order_catalogue(rows, prices, "newest");
    assert_eq!(newest[0].name, "Cup");
    assert_eq!(newest[2].name, "Beaker");

    let page = draw::catalogue_page(
        "default",
        "en",
        &CataloguePage {
            title: "Shop",
            crumbs: &[],
            items: &newest,
            filters: &[],
            prices: &[],
            bases: &[],
            tree: &[],
            view: "grid",
            sort: "price_asc",
            path: "/shop",
            attributes: &[],
            tender: &xlarge_module_website::tender::Tender::lira(),
            detail: true,
        },
    );
    assert!(page.contains("class=\"cards grid\""), "{page}");
    assert!(page.contains("aria-label=\"Catalogue\""), "{page}");
    assert!(
        page.contains("href=\"/shop?view=grid&amp;sort=price_asc\""),
        "{page}"
    );
    assert!(page.contains("aria-current=\"true\""), "{page}");
    assert!(page.contains(">Grid<"), "{page}");
    assert!(page.contains(">Price, low to high<"), "{page}");
}
