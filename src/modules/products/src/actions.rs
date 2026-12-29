//! What a caller may do with a product.

mod definitions;
mod records;
mod subjects;

pub use definitions::definitions;
pub use records::{SEARCH_FILTER, archive, convert, create, get, list, restore, scan, update};
pub use subjects::SUBJECTS;

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            // A record named here is one every company shares.
            "products.add_attribute",
            "products.add_attribute_value",
            "products.add_category",
            "products.add_tag",
            "products.add_variant",
            "products.archive",
            "products.archive_attribute",
            "products.archive_variant",
            "products.create",
            "products.restore",
            "products.restore_attribute",
            "products.restore_variant",
            "products.set_attributes",
            "products.set_combo",
            "products.set_tags",
            "products.update",
            "products.update_category",
            "products.update_tag",
            "products.variant",
        ],
    };
