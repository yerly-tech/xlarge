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
//!     name: "payment.keeps_the_ledger",
//!     action: "stock.receive",
//!     when: When::After,
//!     summary: "Write the receipt into the ledger",
//!     handler: |ctx, input, answer| Box::pin(async move { Ok(()) }),
//! }
//! ```

use xlarge_platform::registry::{HookDef, When};

pub fn definitions() -> Vec<HookDef> {
    vec![HookDef {
        name: "payment.quote_advance",
        action: "sales.order_from_quote",
        when: When::After,
        summary: "Apply a quote payment to its new order",
        handler: |ctx, _, answer| {
            Box::pin(async move {
                if let Some(id) = answer.as_ref().and_then(|a| a["id"].as_str()) {
                    crate::engine::carry_quote(&ctx, id).await?;
                }
                Ok(())
            })
        },
    }]
}
