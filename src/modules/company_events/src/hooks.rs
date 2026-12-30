//! What this module runs around another module's actions.
//!
//! A hook is the only way a module reaches into another module's work, and it
//! is deliberately narrow: it may refuse, and it may do something of its own,
//! and it may not change what the caller is answered with.
//!
//! A **before** hook runs first and its refusal is the caller's answer — that
//! is where a module stops another module's write, while there is still nothing
//! to undo. An **after** hook is shown what the action answered and cannot
//! refuse: the write has already happened, and saying it failed would be a lie
//! about the row.
//!
//! Every name here must also be listed in `module.toml` under
//! `[extends] hooks`, and must name an action this build has. Both are checked.
//!
//! ```ignore
//! HookDef {
//!     name: "company_events.keeps_the_ledger",
//!     action: "stock.receive",
//!     when: When::After,
//!     summary: "Write the receipt into the ledger",
//!     handler: |ctx, input, answer| Box::pin(async move { Ok(()) }),
//! }
//! ```

use xlarge_platform::registry::{HookDef, When};

pub fn definitions() -> Vec<HookDef> {
    let paid = HookDef {
        name: "company_events.payment_confirms",
        action: "payment.iyzico_webhook",
        when: When::After,
        summary: "Confirm the ticket or booth when its payment is done",
        handler: |ctx, _input, answer| {
            Box::pin(async move {
                let Some(answer) = answer else {
                    return Ok(());
                };
                if answer.get("state").and_then(|value| value.as_str()) != Some("done") {
                    return Ok(());
                }
                let Some(id) = answer.get("id").and_then(|value| value.as_str()) else {
                    return Ok(());
                };
                if id.is_empty() {
                    return Ok(());
                }
                crate::paid::settle_done(&ctx, id).await
            })
        },
    };
    vec![
        HookDef {
            name: "company_events.check_booth_transfer",
            action: "payment.confirm",
            when: When::Before,
            summary: "Check the event before confirming a booth transfer",
            handler: |ctx, input, _| {
                Box::pin(async move {
                    if let Some(id) = input["id"].as_str()
                        && let Some(booking) =
                            xlarge_module_payment::published::pending_booth_transfer(&ctx, id)
                                .await?
                    {
                        crate::booths::check_event(ctx.handle(), &booking).await?;
                    }
                    Ok(())
                })
            },
        },
        HookDef {
            name: "company_events.transfer_confirms",
            action: "payment.confirm",
            ..paid
        },
        paid,
    ]
}
