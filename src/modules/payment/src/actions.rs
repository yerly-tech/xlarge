//! What a caller may do with a payment provider (spec 185).

use xlarge_platform::error::AppError;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef, WriteCompany};
use xlarge_platform::wire::read;

use crate::cards;
use crate::credits;
use crate::engine;
use crate::model::{NoticeIn, OpenIn, Save};
use crate::settings;
use crate::terminal;

/// What each write is about, for the chain (spec 008). The provider's id is
/// its kind.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "payment.resolve_advance",
        kind: "payment_transaction",
        id: "id",
    },
    SubjectDef {
        action: "payment.save",
        kind: "payment_provider",
        id: "kind",
    },
    SubjectDef {
        action: "payment.iyzico_webhook",
        kind: "payment_transaction",
        id: "id",
    },
    SubjectDef {
        action: "payment.open_link",
        kind: "payment_transaction",
        id: "id",
    },
    SubjectDef {
        action: "payment.open_paytr_link",
        kind: "payment_transaction",
        id: "id",
    },
    SubjectDef {
        action: "payment.confirm",
        kind: "payment_transaction",
        id: "id",
    },
    SubjectDef {
        action: "payment.refund",
        kind: "payment_transaction",
        id: "id",
    },
];

/// A transfer names an account by IBAN. Other settings use the current company.
pub const WRITE_COMPANIES: &[WriteCompany] = &[
    WriteCompany {
        action: "payment.save",
        fields: &["kind", "currency", "iban"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let save: Save =
                    serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                settings::transfer_company(handle, save).await
            })
        },
    },
    WriteCompany {
        action: "payment.open_link",
        fields: &["documentKind", "documentId"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let kind: String = read(input["documentKind"].clone())?;
                let id: String = read(input["documentId"].clone())?;
                engine::document_company(ctx, kind.trim(), id.trim())
                    .await
                    .map(Some)
            })
        },
    },
    of_transaction("payment.confirm", &["id"]),
    of_transaction("payment.refund", &["id"]),
    // The quote or the invoice whose screen it is, not a payment.
    WriteCompany {
        action: "payment.open_paytr_link",
        fields: &["id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let id: String = read(input["id"].clone())?;
                let kind = engine::kind_on_screen(ctx, id.trim()).await?;
                engine::document_company(ctx, kind, id.trim())
                    .await
                    .map(Some)
            })
        },
    },
    of_transaction("payment.resolve_advance", &["id"]),
    of_transaction("payment.iyzico_webhook", &["conversationId"]),
    WriteCompany {
        action: "payment.apply_late",
        fields: &["id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let id: String = read(input["id"].clone())?;
                engine::order_company(ctx, id.trim()).await
            })
        },
    },
    // The order's number, as PayTR and the list say it.
    WriteCompany {
        action: "payment.dealt_with",
        fields: &["order"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let order: String = read(input["order"].clone())?;
                engine::order_company(ctx, order.trim()).await
            })
        },
    },
];

const fn of_transaction(action: &'static str, fields: &'static [&'static str]) -> WriteCompany {
    WriteCompany {
        action,
        fields,
        resolve: |ctx, input| {
            Box::pin(async move {
                let id: String = read(if input["id"].is_null() {
                    input["conversationId"].clone()
                } else {
                    input["id"].clone()
                })?;
                engine::transaction_company(ctx, &id).await.map(Some)
            })
        },
    }
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "payment.settings",
            permission: "payment.read",
            kind: ActionKind::Read,
            confirm: false,
            // Money, and whether a sealed key is kept. A script is not granted
            // it: only a daily-work module may mark an action safe (spec 135).
            script_safe: false,
            summary: "The workspace's payment providers, and whether a secret is kept",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let shown = settings::shown(&ctx).await?;
                    serde_json::to_value(shown).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.save",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Turn one payment provider on or off, and seal an iyzico key",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Save =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let kind = settings::kind_of(&input.kind)?;
                    if let Some(before) = settings::provider(ctx.handle(), kind).await? {
                        ctx.remember(&before);
                    }
                    let shown = settings::save(&ctx, input).await?;
                    serde_json::to_value(shown).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.iyzico_webhook",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A signed iyzico notice for one payment",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // The signature is checked inside, before any write. A
                    // before-image here would record a notice that was refused.
                    let notice: NoticeIn =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let attempt = engine::webhook(&ctx, notice).await?;
                    serde_json::to_value(attempt)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        // PayTR's status page, asked about the orders whose notice has not come:
        // by the job every five minutes, and by a person from the settings.
        ActionDef {
            name: "payment.ask_paytr",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask PayTR about the payments it has not told us the end of",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let came_to = engine::paytr_ask(&ctx).await?;
                    let nothing = came_to.is_nothing();
                    let answer = serde_json::to_value(came_to)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    Ok(if nothing {
                        xlarge_platform::registry::unchanged(answer)
                    } else {
                        answer
                    })
                })
            },
        },
        // The same for iyzico: the pages nobody came back from.
        ActionDef {
            name: "payment.ask_iyzico",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask iyzico about the payment pages it has not told us the end of",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let came_to = engine::iyzico_ask(&ctx).await?;
                    let nothing = came_to.is_nothing();
                    let answer = serde_json::to_value(came_to)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    Ok(if nothing {
                        xlarge_platform::registry::unchanged(answer)
                    } else {
                        answer
                    })
                })
            },
        },
        ActionDef {
            name: "payment.to_deal_with",
            permission: "payment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The PayTR and iyzico payments a person may mark as dealt with",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    // Up to this page's end and one more, which says there is
                    // another page.
                    let from = page
                        .cursor
                        .as_deref()
                        .and_then(|cursor| cursor.parse::<u32>().ok())
                        .unwrap_or(0);
                    let most = from.saturating_add(page.probe()) as usize;
                    let rows = engine::may_be_dealt_with(&ctx, page.searched().unwrap_or(""), most)
                        .await?;
                    serde_json::to_value(xlarge_platform::page::Listing::of_all(rows, &page))
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.resolve_advance",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Identify a possible duplicate advance receipt as the same or a separate payment",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id: String = read(input["id"].clone())?;
                    let same: bool = read(input["same"].clone())?;
                    engine::resolve_advance(&ctx, id.trim(), same).await?;
                    let code = if same {
                        "payment.advance_same"
                    } else {
                        "payment.advance_separate"
                    };
                    Ok(serde_json::json!({"id":id.trim(),"same":same,"said":{"code":code}}))
                })
            },
        },
        ActionDef {
            name: "payment.apply_late",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Apply a receipt from a closed request to its original order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id: String = read(input["id"].clone())?;
                    engine::apply_late(&ctx, id.trim()).await?;
                    Ok(
                        serde_json::json!({"id":id.trim(),"said":{"code":"audit.action.payment.apply_late"}}),
                    )
                })
            },
        },
        ActionDef {
            name: "payment.dealt_with",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark a PayTR or iyzico payment that could not be placed as dealt with",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    struct Of {
                        order: String,
                    }
                    let of: Of =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    engine::dealt_with(&ctx, &of.order).await?;
                    Ok(serde_json::json!({ "order": of.order.trim() }))
                })
            },
        },
        ActionDef {
            name: "payment.for_document",
            permission: "payment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The pay link already opened for one quote or invoice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let rows = engine::for_document(&ctx, &input).await?;
                    serde_json::to_value(rows).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.open_link",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the pay link for one quote or invoice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OpenIn =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let attempt = engine::open_link(
                        &ctx,
                        &input.provider,
                        &input.document_kind,
                        &input.document_id,
                    )
                    .await?;
                    serde_json::to_value(attempt)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.offers",
            permission: "payment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether a PayTR pay link can be opened for one quote or invoice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let offers = engine::offers(&ctx, &input).await?;
                    serde_json::to_value(offers)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.open_paytr_link",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the PayTR pay link for the quote or invoice on screen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    struct At {
                        id: String,
                    }
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let attempt = engine::open_paytr_link(&ctx, &at.id).await?;
                    serde_json::to_value(attempt)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        // Spec 185: a transfer stays pending until a person confirms it, and
        // a refund is that person recording the kurus returned. Both are
        // writes through this door.
        ActionDef {
            name: "payment.confirm",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Confirm a pending bank transfer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    struct At {
                        id: String,
                    }
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let attempt = engine::confirm(&ctx, &at.id).await?;
                    serde_json::to_value(attempt)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.refundable",
            permission: "payment.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Review a payment and any use of the purchase before refunding it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { engine::returns::preview(&ctx, input["id"].as_str()).await })
            },
        },
        ActionDef {
            name: "payment.refund",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            // turkish-on-purpose: the official currency subdivision in the published API summary.
            summary: "Record the kuruş given back on a payment",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { engine::returns::submit(&ctx, input).await })
            },
        },
        // Stored cards and the till's terminal (spec 192, group F): the card
        // number goes to the provider once and only its token is kept.
        ActionDef {
            name: "payment.cards",
            permission: "payment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The cards this workspace keeps, by token, brand and last four digits",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = cards::listed(ctx.handle()).await?;
                    let providers = cards::available();
                    let choices: Vec<_> = rows
                        .iter()
                        .filter(|card| providers.contains(&card.provider.as_str()))
                        .map(|card| {
                            let name = format!(
                                "{} {} …{} {}",
                                card.provider,
                                card.brand,
                                card.last_four,
                                card.label.as_deref().unwrap_or_default()
                            );
                            serde_json::json!({"id":card.id, "name": name.trim()})
                        })
                        .collect();
                    let terminal = terminal::available();
                    serde_json::to_value(serde_json::json!({
                        "cards": rows,
                        "missingKey": cards::keys_missing(),
                        "canStore": !providers.is_empty(),
                        "providers": providers,
                        "hasCards": !choices.is_empty(),
                        "choices": choices,
                        "terminal": terminal,
                        "canStart": terminal && terminal::check_currency(&ctx).await.is_ok(),
                    }))
                    .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.store_card",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Hand a card number to the provider once and keep only its token",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let card: cards::CardIn =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let stored = cards::store(&ctx, card).await?;
                    serde_json::to_value(cards::shown_of(&stored))
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.charge_card",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            // turkish-on-purpose: the official currency subdivision in the published API summary.
            summary: "Charge a stored card by its token, in whole kuruş",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asking: cards::Charging =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    serde_json::to_value(cards::charge(&ctx, asking).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.delete_card",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Forget a stored card here and at the provider",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    struct At {
                        id: String,
                    }
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let forgotten = cards::delete(&ctx, &at.id).await?;
                    serde_json::to_value(cards::shown_of(&forgotten))
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.terminal_start",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a payment on the till's card terminal",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: terminal::Starting =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    serde_json::to_value(terminal::start(&ctx, asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.terminal_read",
            permission: "payment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Read where a terminal payment stands",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    let at: terminal::At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    serde_json::to_value(terminal::read(&at.id).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "payment.terminal_reverse",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Reverse a terminal payment",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    let at: terminal::At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    serde_json::to_value(terminal::reverse(&at.id).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        // The credit wallet (spec 192, the `iap` row): bought through this
        // engine, spent by the services that call outside.
        ActionDef {
            name: "payment.credits",
            permission: "payment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's credit wallet, its packages and its ledger",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let mut data = serde_json::to_value(credits::shown(&ctx).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    let providers = crate::engine::credit_providers(&ctx).await?;
                    let amounts: Vec<_> = xlarge_module_partners::published::PACKAGES
                        .into_iter()
                        .filter(|_| !providers.is_empty())
                        .map(|p| p.credits)
                        .collect();
                    if let Some(purchases) = data["purchases"].as_array_mut() {
                        for purchase in purchases {
                            if purchase["state"] != "pending" {
                                continue;
                            }
                            // A stop after opening the payment may have left
                            // the purchase without its transaction id.
                            let id = match purchase["transaction"].as_str() {
                                Some(id) => Some(id.to_owned()),
                                None => {
                                    crate::engine::existing_document(
                                        ctx.handle(),
                                        "credit",
                                        purchase["id"].as_str().unwrap_or_default(),
                                    )
                                    .await?
                                }
                            };
                            if let Some(id) = id
                                && let Ok(Some(text)) = crate::engine::instructions(&ctx, &id).await
                            {
                                purchase["instructions"] = text.into();
                            }
                        }
                    }
                    data["noMethod"] = providers.is_empty().into();
                    data["amounts"] = serde_json::json!(amounts);
                    data["providers"] = serde_json::json!(providers);
                    Ok(data)
                })
            },
        },
        ActionDef {
            name: "payment.buy_credits",
            permission: "payment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Buy one credit package through a payment provider",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let buy: credits::Buy =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    serde_json::to_value(credits::buy(&ctx, buy).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[],
        current: &[
            "payment.ask_iyzico",
            "payment.ask_paytr",
            "payment.buy_credits",
            "payment.charge_card",
            "payment.delete_card",
            "payment.store_card",
            "payment.terminal_reverse",
            "payment.terminal_start",
        ],
    };
