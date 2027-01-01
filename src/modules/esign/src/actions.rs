//! What this module can be asked to do (spec 098).

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::matrix;
use crate::model::{ById, Filter, Grant, Sign};
use crate::signing;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub const SUBJECTS: &[SubjectDef] = &[SubjectDef {
    action: "esign.sign",
    kind: "signature",
    id: "id",
}];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "esign.list",
            permission: "esign.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The signatures of this workspace",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&signing::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "esign.my_rights",
            permission: "esign.sign",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Which document kinds and meanings I may sign",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { matrix::mine(&ctx).await }),
        },
        ActionDef {
            name: "esign.get",
            permission: "esign.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One signature: what was signed, by whom, and the digest",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&signing::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "esign.generate_key",
            permission: "esign.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Generate this workspace's signing key, both private halves sealed",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&signing::generate(&ctx).await?) }),
        },
        ActionDef {
            name: "esign.public_key",
            permission: "esign.public",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The public half of this workspace's signing key, for an offline check",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&signing::public_key(&ctx).await?) }),
        },
        ActionDef {
            name: "esign.sign",
            permission: "esign.sign",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Sign a document as the signed-in person, after their password or app code",
            personal: &["password", "appCode"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Sign = read(input)?;
                    out(&signing::sign(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "esign.grant",
            permission: "esign.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Grant a role or a person the right to sign one kind with one meaning",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Grant = read(input)?;
                    out(&matrix::grant(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "esign.revoke",
            permission: "esign.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a signing right away. Signatures already made stay",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&matrix::revoke(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "esign.rights",
            permission: "esign.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Who may sign which kind with which meaning",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&matrix::rights(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "esign.verify",
            permission: "esign.public",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Check both signatures over the statement. An earlier signature returns a notice that verification requires the original document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&signing::verify(&ctx, &input.id).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["esign.generate_key", "esign.grant", "esign.revoke"],
    };
