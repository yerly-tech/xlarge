use xlarge_platform::registry::SubjectDef;

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "manufacturing.start_step",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.done_step",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.skip_step",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_centre",
        kind: "mfg_centre",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.update_centre",
        kind: "mfg_centre",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_bill",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.update_bill",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_part",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.remove_part",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_byproduct",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.remove_byproduct",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_step",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.remove_step",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.make",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.confirm",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.start",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.cancel",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.complete",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.unbuild",
        kind: "mfg_order",
        id: "order",
    },
    SubjectDef {
        action: "manufacturing.split",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.merge",
        kind: "mfg_order",
        id: "id",
    },
];
