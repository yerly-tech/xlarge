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
        action: "purchase.approve",
        subject: "purchase.order",
        summary: "Approve the purchase order this request was raised for",
        // In the approver's transaction: the order is approved, with who said
        // yes and when (docs/invariants.md 323, 325), only if it is still
        // waiting on this very request — an order taken back to draft, or one
        // that changed and asked again, is not approved by an older yes.
        body: "
            UPDATE type::record('purchase_order', $input.order) SET
                state = 'approved', approved_at = time::now(),
                approved_by = $decider,
                version = version + 1
            WHERE state = 'waiting' AND request = $request_id;
        ",
        // Refused or withdrawn, the order is a draft again, in the same
        // transaction. Only an order still waiting on this very request: an
        // older no must not unlock one that was sent again since.
        stopped: "
            UPDATE type::record('purchase_order', $input.order) SET
                state = 'draft', request = NONE,
                version = version + 1
            WHERE state = 'waiting' AND request = $request_id;
        ",
    }]
}
