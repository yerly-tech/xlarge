//! The shop catalogue (spec 179, gap B15). A listing points at a product.
//! The product's name and code are read through that link. A price is not
//! stored here.

mod categories;
mod manage;
mod storefront;
mod view;

pub use categories::{
    CategoryBrowse, arrange, browse_category, category_tree, live_categories, product_crumbs,
    public_paths, theme,
};
pub use manage::{
    category, create_category, create_listing, listing, update_category, update_listing,
};
pub use storefront::{
    base_units, catalogue, offering, optional_picks, page_kurus, public_showroom, search,
    shown_price, shown_prices, variant_offer,
};
pub use view::{
    catalogue_choice, catalogue_href, category_links, order_catalogue, stamp_filters, with_choice,
};

const CATEGORY_FIELDS: &str = "record::id(id) AS id, name, slug, IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent, archived, version";

const LIST_FIELDS: &str = "record::id(id) AS id, record::id(product) AS product, product.sku AS sku, product.name AS name, slug, description, images, IF category = NONE THEN NONE ELSE record::id(category) END AS category, IF category = NONE THEN NONE ELSE category.name END AS category_name, published, seo_title, seo_description, canonical, archived, version, price_kurus, ribbon, content_qty, compare_kurus";
