use xlarge_platform::registry::SubjectDef;

/// What this module publishes.
/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "products.create",
        kind: "product",
        id: "id",
    },
    SubjectDef {
        action: "products.update",
        kind: "product",
        id: "id",
    },
    SubjectDef {
        action: "products.archive",
        kind: "product",
        id: "id",
    },
    SubjectDef {
        action: "products.restore",
        kind: "product",
        id: "id",
    },
    SubjectDef {
        action: "products.add_category",
        kind: "product_category",
        id: "id",
    },
    SubjectDef {
        action: "products.update_category",
        kind: "product_category",
        id: "id",
    },
    SubjectDef {
        action: "products.add_tag",
        kind: "product_tag",
        id: "id",
    },
    SubjectDef {
        action: "products.update_tag",
        kind: "product_tag",
        id: "id",
    },
    SubjectDef {
        action: "products.set_tags",
        kind: "product",
        id: "id",
    },
    SubjectDef {
        action: "products.set_combo",
        kind: "product",
        id: "product",
    },
    SubjectDef {
        action: "products.add_attribute",
        kind: "product_attribute",
        id: "id",
    },
    SubjectDef {
        action: "products.archive_attribute",
        kind: "product_attribute",
        id: "id",
    },
    SubjectDef {
        action: "products.restore_attribute",
        kind: "product_attribute",
        id: "id",
    },
    SubjectDef {
        action: "products.add_attribute_value",
        kind: "product_attribute_value",
        id: "id",
    },
    SubjectDef {
        action: "products.set_attributes",
        kind: "product",
        id: "id",
    },
    SubjectDef {
        action: "products.add_variant",
        kind: "product_variant",
        id: "id",
    },
    SubjectDef {
        action: "products.variant",
        kind: "product_variant",
        id: "id",
    },
    SubjectDef {
        action: "products.archive_variant",
        kind: "product_variant",
        id: "id",
    },
    SubjectDef {
        action: "products.restore_variant",
        kind: "product_variant",
        id: "id",
    },
];
