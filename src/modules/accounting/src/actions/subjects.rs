use super::*;

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "accounting.set_kpi",
        kind: "kpi",
        id: "kpi",
    },
    SubjectDef {
        action: "accounting.add_account",
        kind: "account",
        id: "id",
    },
    SubjectDef {
        action: "accounting.update_account",
        kind: "account",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_entry",
        kind: "journal_entry",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_simple_entry",
        kind: "journal_entry",
        id: "id",
    },
    SubjectDef {
        action: "accounting.hold_entry",
        kind: "journal_draft",
        id: "id",
    },
    SubjectDef {
        action: "accounting.adjust",
        kind: "journal_entry",
        id: "id",
    },
    SubjectDef {
        action: "accounting.reverse",
        kind: "journal_entry",
        id: "id",
    },
    SubjectDef {
        action: "accounting.close_period",
        kind: "fiscal_period",
        id: "id",
    },
    SubjectDef {
        action: "accounting.reopen_period",
        kind: "fiscal_period",
        id: "id",
    },
    SubjectDef {
        action: "accounting.grant_exception",
        kind: "period_exception",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_deferral",
        kind: "deferral",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_analytic_plan",
        kind: "analytic_plan",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_analytic_account",
        kind: "analytic_account",
        id: "id",
    },
    SubjectDef {
        action: "accounting.set_distribution",
        kind: "analytic_distribution",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_analytic_model",
        kind: "analytic_model",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_budget",
        kind: "budget",
        id: "id",
    },
    SubjectDef {
        action: "accounting.update_budget",
        kind: "budget",
        id: "id",
    },
    SubjectDef {
        action: "accounting.archive_budget",
        kind: "budget",
        id: "id",
    },
    SubjectDef {
        action: "accounting.restore_budget",
        kind: "budget",
        id: "id",
    },
    SubjectDef {
        action: "accounting.add_budget_line",
        kind: "budget",
        id: "budget",
    },
    SubjectDef {
        action: "accounting.update_budget_line",
        kind: "budget_line",
        id: "id",
    },
];
