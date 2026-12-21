use xlarge_platform::registry::SubjectDef;

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "invoice.create",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.from_order",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.update",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.remove_line",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.issue",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.set_autopost",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.cancel",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.set_partner_fiscal",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "invoice.save_fiscal_position",
        kind: "fiscal_position",
        id: "id",
    },
    SubjectDef {
        action: "invoice.map_fiscal_tax",
        kind: "fiscal_position",
        id: "id",
    },
    SubjectDef {
        action: "invoice.map_fiscal_account",
        kind: "fiscal_position",
        id: "id",
    },
    // What was paid and returned is in the invoice's own history (spec 026).
    SubjectDef {
        action: "invoice.record_payment",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.void_payment",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.start_return",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.add_return_line",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.void_return",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.credit_note",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.debit_note",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.set_incoterm",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.apply_payment_term",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.save_payment_term",
        kind: "payment_term",
        id: "id",
    },
    SubjectDef {
        action: "invoice.send",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.set_product_letter",
        kind: "product",
        id: "product",
    },
    SubjectDef {
        action: "invoice.set_tax_policy",
        kind: "invoice_tax_policy",
        id: "rounding",
    },
    SubjectDef {
        action: "invoice.add_tax_group",
        kind: "invoice_tax_group",
        id: "id",
    },
];
