use super::*;

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "purchase.create_order",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.update_order",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.set_billing",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.lock_order",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.unlock_order",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.send_order",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.send_rfq",
        kind: "rfq",
        id: "id",
    },
    SubjectDef {
        action: "purchase.add_blanket",
        kind: "purchase_blanket",
        id: "id",
    },
    SubjectDef {
        action: "purchase.add_blanket_line",
        kind: "purchase_blanket",
        id: "id",
    },
    SubjectDef {
        action: "purchase.open_blanket",
        kind: "purchase_blanket",
        id: "id",
    },
    SubjectDef {
        action: "purchase.close_blanket",
        kind: "purchase_blanket",
        id: "id",
    },
    SubjectDef {
        action: "purchase.submit",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.withdraw",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.cancel",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.remove_line",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.add_line",
        kind: "purchase_order",
        id: "order",
    },
    SubjectDef {
        action: "purchase.apply_matrix",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.set_supplier_price",
        kind: "supplier_price",
        id: "id",
    },
    SubjectDef {
        action: "purchase.add_rfq_line",
        kind: "rfq",
        id: "id",
    },
    SubjectDef {
        action: "purchase.update_line",
        kind: "purchase_order",
        id: "order",
    },
    SubjectDef {
        action: "purchase.receive",
        kind: "purchase_order",
        id: "order",
    },
    SubjectDef {
        action: "purchase.enter_invoice",
        kind: "purchase_order",
        id: "id",
    },
    SubjectDef {
        action: "purchase.debit_note",
        kind: "purchase_invoice",
        id: "id",
    },
    SubjectDef {
        action: "purchase.apply_payment_term",
        kind: "purchase_invoice",
        id: "id",
    },
    SubjectDef {
        action: "purchase.record_payment",
        kind: "purchase_invoice",
        id: "id",
    },
    SubjectDef {
        action: "purchase.void_payment",
        kind: "purchase_payment",
        id: "id",
    },
    SubjectDef {
        action: "purchase.raise_request",
        kind: "material_request",
        id: "id",
    },
    SubjectDef {
        action: "purchase.approve_request",
        kind: "material_request",
        id: "id",
    },
    SubjectDef {
        action: "purchase.reject_request",
        kind: "material_request",
        id: "id",
    },
    SubjectDef {
        action: "purchase.advance_request",
        kind: "material_request",
        id: "id",
    },
    SubjectDef {
        action: "purchase.post_intercompany",
        kind: "intercompany_bill",
        id: "id",
    },
];
