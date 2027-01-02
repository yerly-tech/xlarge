//! What this module does only once somebody else has approved it.
//!
//! An **effect** is the work itself, written as SurrealQL, and it runs inside
//! the approving transaction. That is the whole point: the decision and the
//! thing decided land together or neither lands. A module that did its work
//! after the decision returned would have a window in which the request says
//! approved and nothing has happened.
//!
//! The body is handed three things and nothing else: `$input`, the JSON the
//! asker sent, `$about`, the row the request names, and `$decider`, the person
//! who said yes. It never sees the asker's session, because the asker is not
//! the one acting.
//!
//! An effect names the one `subject` it may be approved under. The subject is
//! what chose the policy deciding it, so a request raised under any other
//! subject — however gentle its policy — cannot run this work.
//!
//! Every effect here must also be listed in `module.toml` under
//! `[extends] approvals`, and its `action` must be an action this build has.
//! Both are checked.

use xlarge_platform::approval::EffectDef;

pub fn definitions() -> Vec<EffectDef> {
    vec![EffectDef {
        action: "employees.leave",
        subject: "employees.leaving",
        summary: "Record that somebody has left, as the request asked",
        // What `employees.leave` writes, in the approver's transaction: the
        // day, the card archived, the phone cleared and the department they
        // headed left without a head. A card that has left meanwhile refuses
        // it, and the decision with it; the schema's leaving event refuses a
        // day before they were hired.
        body: "
            LET $card = type::record('employees', $input.id);
            IF (SELECT VALUE archived FROM ONLY $card) = true {
                THROW '{\"code\":\"employees.already_left\",\"field\":\"leftAt\"}'
            };
            LET $named = IF ($input.reason ?? NONE) = NONE OR $input.reason = '' THEN ''
                ELSE $input.reason END;
            IF $named != '' {
                IF !record::exists(type::record('leaving_reason', $named)) {
                    THROW '{\"code\":\"employees.no_such_reason\",\"field\":\"reason\"}'
                };
                IF (SELECT VALUE archived FROM ONLY type::record('leaving_reason', $named)) = true {
                    THROW '{\"code\":\"employees.reason_archived\",\"field\":\"reason\"}'
                };
            };
            UPDATE $card SET left_at = $input.left_at, archived = true, phone = NONE,
                heads = NONE,
                leaving_reason = IF $named = '' THEN NONE
                    ELSE type::record('leaving_reason', $named) END,
                version = version + 1;
        ",
        stopped: "",
    }]
}
