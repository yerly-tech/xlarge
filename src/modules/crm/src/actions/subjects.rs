use super::*;

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "crm.create",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.update",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.move",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.win",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.lose",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.reopen",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.make_partner",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.add_pipeline",
        kind: "crm_pipeline",
        id: "id",
    },
    SubjectDef {
        action: "crm.open_deal",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.schedule_meeting",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "crm.move_deal",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.win_deal",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.lose_deal",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.reopen_deal",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.set_stage_robot",
        kind: "crm_stage",
        id: "id",
    },
    SubjectDef {
        action: "crm.receive_whatsapp",
        kind: "crm_lead",
        id: "lead",
    },
    SubjectDef {
        action: "crm.send_whatsapp",
        kind: "crm_lead",
        id: "lead",
    },
    SubjectDef {
        action: "crm.set_team",
        kind: "crm_team",
        id: "id",
    },
    SubjectDef {
        action: "crm.set_assign_rule",
        kind: "crm_assign_rule",
        id: "id",
    },
    SubjectDef {
        action: "crm.assign_lead",
        kind: "crm_lead",
        id: "id",
    },
    SubjectDef {
        action: "crm.assign_deal",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.set_recurring",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.set_recurring_plan",
        kind: "crm_deal",
        id: "id",
    },
    SubjectDef {
        action: "crm.add_recurring_plan",
        kind: "crm_recurring_plan",
        id: "id",
    },
    SubjectDef {
        action: "crm.add_activity_plan",
        kind: "crm_activity_plan",
        id: "id",
    },
    SubjectDef {
        action: "crm.add_plan_step",
        kind: "crm_activity_plan_step",
        id: "id",
    },
    SubjectDef {
        action: "crm.apply_activity_plan",
        kind: "crm_lead",
        id: "lead",
    },
];
