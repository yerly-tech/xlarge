//! What the documents module can be asked to do (spec 021), as the registry
//! dispatches it.

use serde::{Deserialize, Serialize};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{At, ById, ContractFilter, DocumentFilter};
use crate::{contracts, documents};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that opens its record's own screen next.
fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// The partner whose contracts a card shows.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfPartner {
    #[serde(alias = "id")]
    partner: String,
}

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "documents.register",
        kind: "document",
        id: "id",
    },
    SubjectDef {
        action: "documents.update",
        kind: "document",
        id: "id",
    },
    SubjectDef {
        action: "documents.publish",
        kind: "document",
        id: "id",
    },
    SubjectDef {
        action: "documents.recall",
        kind: "document",
        id: "id",
    },
    SubjectDef {
        action: "documents.file_into",
        kind: "document",
        id: "id",
    },
    SubjectDef {
        action: "documents.take_out",
        kind: "document",
        id: "id",
    },
    SubjectDef {
        action: "documents.hand",
        kind: "document",
        id: "id",
    },
    SubjectDef {
        action: "documents.acknowledge",
        kind: "document",
        id: "document",
    },
    SubjectDef {
        action: "documents.request_signature",
        kind: "document",
        id: "document",
    },
    SubjectDef {
        action: "documents.sign",
        kind: "document",
        id: "document",
    },
    SubjectDef {
        action: "documents.decline",
        kind: "document",
        id: "document",
    },
    SubjectDef {
        action: "documents.add_folder",
        kind: "document_folder",
        id: "id",
    },
    SubjectDef {
        action: "documents.update_folder",
        kind: "document_folder",
        id: "id",
    },
    SubjectDef {
        action: "documents.delete_folder",
        kind: "document_folder",
        id: "id",
    },
    SubjectDef {
        action: "documents.new_contract",
        kind: "contract",
        id: "id",
    },
    SubjectDef {
        action: "documents.update_contract",
        kind: "contract",
        id: "id",
    },
    SubjectDef {
        action: "documents.activate_contract",
        kind: "contract",
        id: "id",
    },
    SubjectDef {
        action: "documents.expire_contract",
        kind: "contract",
        id: "id",
    },
    SubjectDef {
        action: "documents.renew_contract",
        kind: "contract",
        id: "id",
    },
    SubjectDef {
        action: "documents.terminate_contract",
        kind: "contract",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "documents.documents",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of documents, newest first, by state and the ones in no folder",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: DocumentFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&documents::list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "documents.unfiled",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The documents in no folder",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&documents::unfiled(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "documents.document",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One document, its versions, folders, readers and signature requests",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&documents::get_for(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "documents.register",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new document with its file or reference, numbered, at version one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = documents::register(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:documents.document", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "documents.update",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A document's category, partner, note or review date corrected",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&documents::update(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.publish",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A new version; the one in force is kept exactly in the history",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&documents::publish(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.recall",
            permission: "documents.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A document recalled once, with a reason; it takes no new version",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&documents::recall(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.file",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The file of a document's version in force, for its download",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    documents::file_of(ctx.handle(), &at.id).await
                })
            },
        },
        ActionDef {
            name: "documents.revision",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One earlier version of a document, as it was published",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&documents::revision(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "documents.revision_file",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The file of an earlier version, for its download",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    documents::revision_file(ctx.handle(), &at.id).await
                })
            },
        },
        ActionDef {
            name: "documents.folders",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every folder, by name, with its parent",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&documents::folders(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "documents.folder",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One folder, what is filed in it and the folders under it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&documents::folder(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "documents.add_folder",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new folder, at the root or under another",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = documents::add_folder(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:documents.folder", &found.id)
                })
            },
        },
        ActionDef {
            name: "documents.update_folder",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A folder renamed or moved under another",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&documents::update_folder(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.delete_folder",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A folder deleted; the folders under it move to the root, its documents stay",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&documents::delete_folder(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "documents.file_into",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A document filed in a folder, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&documents::file_into(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.take_out",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A document taken out of a folder; out of one it is not in, nothing happens",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&documents::take_out(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.people",
            permission: "documents.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to hand a document to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&documents::people(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "documents.hand",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A document's version in force handed to a person, or to everybody with a role, once each",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&documents::hand(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.my_reading",
            permission: "documents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What the person signed in still has to read",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&documents::my_reading(&ctx).await?) })
            },
        },
        ActionDef {
            name: "documents.acknowledge",
            permission: "documents.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A document read and acknowledged, once, by the person it was handed to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&documents::acknowledge(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "documents.request_signature",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A request for somebody to sign a document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&documents::request_signature(&ctx, read(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "documents.signature",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One signature request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&documents::signature(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "documents.sign",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A pending signature request marked signed, with the time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&documents::decide_signature(&ctx, at, "signed").await?)
                })
            },
        },
        ActionDef {
            name: "documents.decline",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A pending signature request marked declined",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&documents::decide_signature(&ctx, at, "declined").await?)
                })
            },
        },
        ActionDef {
            name: "documents.contracts",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of contracts, by state, kind and the ones expiring soon",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: ContractFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&contracts::list(&ctx, page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "documents.contract",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One contract, whether it ends soon, and its amendment trail",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&contracts::get(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "documents.new_contract",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new contract, numbered, as a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = contracts::create(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:documents.contract", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "documents.update_contract",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A contract's terms changed; past the draft, the terms before are kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&contracts::update(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "documents.activate_contract",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A draft contract in force",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&contracts::step(&ctx, at, &["draft"], "active").await?)
                })
            },
        },
        ActionDef {
            name: "documents.expire_contract",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An active contract expired",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&contracts::step(&ctx, at, &["active"], "expired").await?)
                })
            },
        },
        ActionDef {
            name: "documents.renew_due",
            permission: "documents.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Renew due active contracts with an explicit term in months",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { out(&contracts::renew_due(&ctx).await?) }),
        },
        ActionDef {
            name: "documents.renew_contract",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An expired contract in force again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&contracts::step(&ctx, at, &["expired"], "active").await?)
                })
            },
        },
        ActionDef {
            name: "documents.terminate_contract",
            permission: "documents.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An active contract terminated; it changes no more",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&contracts::step(&ctx, at, &["active"], "terminated").await?)
                })
            },
        },
        ActionDef {
            name: "documents.delete_contract",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A draft contract thrown away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    contracts::delete_draft(&ctx, at).await?;
                    Ok(serde_json::json!({}))
                })
            },
        },
        ActionDef {
            name: "documents.partner_contracts",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A partner's contracts, for the card on its screen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: OfPartner = read(input)?;
                    out(&contracts::of_partner(ctx.handle(), &of.partner).await?)
                })
            },
        },
        // Stock pictures (spec 192, group D): a search, and the choice that
        // copies one into this workspace's files. Nothing is hot-linked.
        ActionDef {
            name: "documents.stock_images",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Search a stock picture library; without a key it answers that it has none",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    // The table reads rows, while the notice beside it needs
                    // the library's availability even before the first search.
                    if input == serde_json::json!({"statusOnly": true}) {
                        return Ok(serde_json::json!({"missingKey": !crate::content::key_set()}));
                    }
                    let wanted: crate::content::Wanted = read(input)?;
                    let mut answer = out(&crate::content::find(&wanted).await?)?;
                    answer["rows"] = answer["pictures"].clone();
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "documents.save_stock_image",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Copy a chosen stock picture into the workspace's files and register it as a document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let chosen: crate::content::Choosing = read(input)?;
                    let document = crate::content::choose(&ctx, chosen).await?;
                    leading_to(&document, "documents.document", &document.row.id)
                })
            },
        },
        // Post and print (spec 192, group E): a letter to a postal provider,
        // and a confirmed order to a print-on-demand service. What each sent
        // is kept as a dispatch row with the provider's reference.
        ActionDef {
            name: "documents.dispatches",
            permission: "documents.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What this workspace posted or printed, and its provider's state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    struct Of {
                        #[serde(default)]
                        id: Option<String>,
                    }
                    let of: Of = serde_json::from_value(input).unwrap_or(Of { id: None });
                    let subject = of.id.map(|id| format!("invoice:{id}"));
                    out(&crate::post::screen_for(ctx.handle(), subject.as_deref()).await?)
                })
            },
        },
        ActionDef {
            name: "documents.post_letter",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post one PDF by a postal provider and keep its reference and state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let posting: crate::post::Posting = read(input)?;
                    out(&crate::post::post_letter(&ctx, posting).await?)
                })
            },
        },
        ActionDef {
            name: "documents.print_order",
            permission: "documents.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Forward a confirmed sales order to the print-on-demand service",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let printing: crate::post::Printing = read(input)?;
                    out(&crate::post::print_order(&ctx, printing).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[xlarge_platform::registry::WriteCompany {
            action: "documents.post_letter",
            fields: &["subject", "invoice", "file"],
            resolve: |ctx, input| Box::pin(crate::post::letter_company(ctx.handle(), input)),
        }],
        records: &[("documents.print_order", "order", "sales_order")],
        current: &[
            "documents.renew_due",
            "documents.add_folder",
            "documents.delete_contract",
            "documents.new_contract",
            "documents.register",
            "documents.save_stock_image",
        ],
    };
