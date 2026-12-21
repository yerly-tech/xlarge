// ─────────────────────────── the owner's actions ───────────────────────────

use serde::Serialize;

use crate::error::{AppError, Result};
use crate::registry::{ActionDef, ActionKind};

use super::provider::{connect, disconnect, shown};

fn read<T: serde::de::DeserializeOwned>(input: serde_json::Value) -> Result<T> {
    serde_json::from_value(input).map_err(|err| {
        tracing::debug!(error = %err, "a single sign-on call was not shaped as expected");
        AppError::new("action.bad_input")
    })
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The owner's: which provider the workspace's people sign in with.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "identity.single_sign_on",
            permission: "identity.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The provider this workspace's people may sign in with, what its published configuration said, and the address to give it; never its secret",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&shown(ctx.handle(), ctx.tenant()).await?) })
            },
        },
        ActionDef {
            name: "identity.connect_single_sign_on",
            permission: "identity.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Connect the provider this workspace's people sign in with, or change it: its issuer, the client id and secret it gave, the button's name and the e-mail domains it may sign in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let before = shown(ctx.handle(), ctx.tenant()).await?;
                    if let Some(provider) = &before.provider {
                        ctx.remember(provider);
                    }
                    out(&connect(ctx.handle(), ctx.tenant(), read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "identity.disconnect_single_sign_on",
            permission: "identity.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take the provider away, with its secret and every account's binding to it; passwords and codes still open the workspace",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let before = shown(ctx.handle(), ctx.tenant()).await?;
                    if let Some(provider) = &before.provider {
                        ctx.remember(provider);
                    }
                    out(&disconnect(ctx.handle(), ctx.tenant()).await?)
                })
            },
        },
    ]
}
