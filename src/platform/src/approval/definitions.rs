use super::{EffectDef, Outcome, decide_with_lender};

/// What a person may do with an approval, as actions.
///
/// Through the registry like everything else, and for the reason the registry
/// exists: the entitlement gate, the permission check and **the audit entry**
/// happen because there is no other way in. `every_decision_lands_in_the_chain`
/// is not a thing this code does — it is a thing it cannot avoid.
///
/// The effects are passed in because they come from the build: the platform
/// cannot name a module, and a module declares what its approved requests do
/// the way it declares a hook.
pub fn definitions(effects: &'static [EffectDef]) -> Vec<crate::registry::ActionDef> {
    // A function pointer cannot capture, so the build's effects reach the
    // handler through a static rather than through a closure.
    static EFFECTS: std::sync::OnceLock<&'static [EffectDef]> = std::sync::OnceLock::new();
    let _ = EFFECTS.set(effects);

    let mut all = vec![
        crate::registry::ActionDef {
            name: "approvals.decide",
            // Anyone who can open the card can stop their own work. A yes
            // still needs approvals.approve and the step's own authority.
            permission: "approvals.read",
            kind: crate::registry::ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Approve or reject one step of a request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Args {
                        step: String,
                        decision: String,
                        reason: Option<String>,
                    }
                    let args: Args = crate::wire::read(input)?;
                    // What it looked like before, so the chain carries the
                    // question as well as the answer.
                    let before = ctx
                        .decision
                        .as_deref()
                        .ok_or_else(|| crate::error::AppError::internal("approvals.not_decided"))?;
                    ctx.remember(before);
                    let (outcome, on_behalf_of, only_decider) = decide_with_lender(
                        &ctx,
                        EFFECTS.get().copied().unwrap_or(&[]),
                        &args.step,
                        &args.decision,
                        args.reason.as_deref(),
                    )
                    .await?;
                    Ok(serde_json::json!({
                        "step": args.step,
                        "request": before.request,
                        "subject": before.subject,
                        "decision": args.decision,
                        "onBehalfOf": on_behalf_of,
                        "onlyDecider": only_decider,
                        "outcome": match outcome {
                            Outcome::Approved => "approved",
                            Outcome::Rejected => "rejected",
                            Outcome::StillWaiting { .. } => "waiting",
                        },
                    }))
                })
            },
        },
        crate::registry::ActionDef {
            name: "approvals.request",
            permission: "approvals.read",
            kind: crate::registry::ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One pending approval for its requester or a current decider",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    struct Args {
                        id: String,
                    }
                    let args: Args = crate::wire::read(input)?;
                    super::waiting::card(&ctx, &args.id).await
                })
            },
        },
        crate::registry::ActionDef {
            name: "approvals.mine",
            permission: "approvals.read",
            kind: crate::registry::ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Requests I made or triggered, including recent decisions",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page = crate::wire::read(input)?;
                    crate::page::answer(super::waiting::mine(&ctx, page).await?).await
                })
            },
        },
        crate::registry::ActionDef {
            name: "approvals.inbox",
            permission: "approvals.read",
            kind: crate::registry::ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What this person could decide right now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // A list action takes a page and answers a `Listing`, like
                    // every other one. This took `|ctx, _|`: the limit and the
                    // cursor a caller sent were thrown away before they were
                    // read, and the answer carried no `nextCursor` for the
                    // client to ask again with.
                    let page: crate::page::Page = crate::wire::read(input)?;
                    crate::page::answer(super::waiting::display_page(&ctx, page).await?).await
                })
            },
        },
    ];
    // The tiers themselves, set by the owner on a screen (spec 009).
    all.extend(crate::tiers::definitions(effects));
    // Authority lent for a range of days (spec 025).
    all.extend(crate::delegation::definitions());
    all
}
