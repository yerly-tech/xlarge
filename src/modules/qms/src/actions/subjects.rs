use xlarge_platform::registry::SubjectDef;

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "qms.open",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.open_from_nonconformity",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.open_from_incident",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.open_from_complaint",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.start",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.close",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.add_action",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.finish_action",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.add_cause",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.record_effectiveness",
        kind: "capa",
        id: "id",
    },
    SubjectDef {
        action: "qms.plan_audit",
        kind: "internal_audit",
        id: "id",
    },
    SubjectDef {
        action: "qms.start_audit",
        kind: "internal_audit",
        id: "id",
    },
    SubjectDef {
        action: "qms.close_audit",
        kind: "internal_audit",
        id: "id",
    },
    SubjectDef {
        action: "qms.add_question",
        kind: "audit_question",
        id: "id",
    },
    SubjectDef {
        action: "qms.change_question",
        kind: "audit_question",
        id: "id",
    },
    SubjectDef {
        action: "qms.answer",
        kind: "internal_audit",
        id: "id",
    },
    SubjectDef {
        action: "qms.add_finding",
        kind: "audit_finding",
        id: "id",
    },
    SubjectDef {
        action: "qms.resolve_finding",
        kind: "audit_finding",
        id: "id",
    },
    SubjectDef {
        action: "qms.verify_finding",
        kind: "audit_finding",
        id: "id",
    },
    SubjectDef {
        action: "qms.close_finding",
        kind: "audit_finding",
        id: "id",
    },
    SubjectDef {
        action: "qms.draft_review",
        kind: "management_review",
        id: "id",
    },
    SubjectDef {
        action: "qms.write_decisions",
        kind: "management_review",
        id: "id",
    },
    SubjectDef {
        action: "qms.add_review_action",
        kind: "management_review",
        id: "id",
    },
    SubjectDef {
        action: "qms.finalise_review",
        kind: "management_review",
        id: "id",
    },
    SubjectDef {
        action: "qms.add_risk",
        kind: "risk",
        id: "id",
    },
    SubjectDef {
        action: "qms.rescore",
        kind: "risk",
        id: "id",
    },
    SubjectDef {
        action: "qms.review_risk",
        kind: "risk",
        id: "id",
    },
    SubjectDef {
        action: "qms.close_risk",
        kind: "risk",
        id: "id",
    },
];
