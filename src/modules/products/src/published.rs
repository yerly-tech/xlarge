//! What another module may ask of this one, without reading its table.
//!
//! Contract rule 10: a module reaches another module's tables only through what
//! that module publishes. This is the Rust half — read-only lookups that turn
//! what a person types into the product another module links to — and the
//! other half is `[publishes] fields` in `module.toml`, the columns another
//! module may read through that link.
//!
//! A lookup runs **before** the caller's write, and that is enough: whatever
//! must still be true at write time is checked in the write, by the schema.
//! `stock_move.product` is a `record<product>` asserting the row exists, so a
//! product that vanished between the lookup and the write is refused there.
//!
//! Absent is `None` or an empty list, never a refusal. The caller knows which
//! of its own fields the code came from, and names its own refusal.
//!
//! What "the same code" means stays here. A SKU is matched through
//! `fn::fold_key`, the fold this module's unique index is built on, so a
//! Turkish code typed in capitals finds the product whose index holds it.

mod barcode;
mod filters;
mod lookup;
mod shop;
mod units;
mod variants;

pub use crate::combos::{ComboPick, chosen, spread};
pub use crate::gs1::Barcode;

pub use barcode::{by_sku_or_barcode, read_barcode};
pub use filters::{FilterAxis, FilterValue, carrying, filter_axes};
pub use lookup::{
    Accounts, Brought, ProductRef, Tracking, accounts_of, bring, by_id, by_sku, catalogue,
    category_exists, category_of, customs_code_of, kind_of, tracking_fields, tracking_of,
    unit_code,
};
pub use shop::{
    MatrixAxis, MatrixGrid, MatrixValue, ShopAxis, ShopValue, ShopVariant, Showroom, for_shop,
    matrix_of, showroom,
};
pub use units::{Counted, FormulaFacts, formula_facts, in_own_unit, per_unit};
pub use variants::{
    VariantChoice, VariantRef, default_variant, variant_by_scan, variant_for, variant_named,
    variant_on_use, variants_of,
};
