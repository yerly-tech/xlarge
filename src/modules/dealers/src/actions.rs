//! What this module publishes (spec 086): the dealers' cards, the catalog and
//! its tiers, the brand page's text and the links to Yerly businesses for the
//! people who run the business; the claim and the orders for the dealer door,
//! which the machine calls.

use serde::Serialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    AssignIn, Assignment, At, BrandChange, ById, Caller, Claim, DealerChange, DealerView,
    DirectoryQuery, Filter, LeadAnswer, Made, NewOrder, Opening, PriceChange, TierChange,
};
use crate::{assign, cards, directory, links, orders};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// A dealer's screen: its card, its link and what it owes.
pub async fn view(ctx: &Ctx, id: &str) -> Result<DealerView> {
    let handle = ctx.handle();
    let card = cards::get(handle, id).await?;
    let link = cards::link_of(handle, id).await?;
    let (owed, currency) = orders::owed(ctx, id).await?;
    let left = card
        .credit_limit
        .map(|limit| (limit - owed).max(rust_decimal::Decimal::ZERO));
    let state = link.as_ref().map(|link| link.state.as_str());
    Ok(DealerView {
        invitable: card.active && state != Some("active"),
        revocable: matches!(state, Some("active" | "pending")),
        archivable: card.active,
        restorable: !card.active,
        card,
        link,
        owed,
        left,
        currency,
    })
}

/// The caller an act at the door is for: the machine acts for
/// `dealer:<link>`, and the link names its dealer and tier, while it is
/// active and the dealer is not archived.
async fn caller(ctx: &Ctx) -> Result<Caller> {
    let principal = ctx.principal();
    let link = principal
        .user
        .strip_prefix("dealer:")
        .filter(|_| principal.kind == "dealer")
        .ok_or_else(|| AppError::forbidden("dealers.door_only"))?;
    links::of_link(ctx.handle(), link)
        .await?
        .ok_or_else(|| AppError::forbidden("dealers.door_only"))
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "dealers.mark",
        kind: "dealer",
        id: "id",
    },
    SubjectDef {
        action: "dealers.update",
        kind: "dealer",
        id: "id",
    },
    SubjectDef {
        action: "dealers.archive",
        kind: "dealer",
        id: "id",
    },
    SubjectDef {
        action: "dealers.restore",
        kind: "dealer",
        id: "id",
    },
    SubjectDef {
        action: "dealers.invite",
        kind: "dealer",
        id: "id",
    },
    SubjectDef {
        action: "dealers.revoke",
        kind: "dealer",
        id: "id",
    },
    SubjectDef {
        action: "dealers.claim",
        kind: "dealer_link",
        id: "id",
    },
    SubjectDef {
        action: "dealers.open_product",
        kind: "dealer_price",
        id: "id",
    },
    SubjectDef {
        action: "dealers.update_price",
        kind: "dealer_price",
        id: "id",
    },
    SubjectDef {
        action: "dealers.close_product",
        kind: "dealer_price",
        id: "id",
    },
    SubjectDef {
        action: "dealers.reopen_product",
        kind: "dealer_price",
        id: "id",
    },
    SubjectDef {
        action: "dealers.place_order",
        kind: "dealer_order",
        id: "id",
    },
    SubjectDef {
        action: "dealers.order_made",
        kind: "dealer_order",
        id: "id",
    },
    SubjectDef {
        action: "dealers.order_failed",
        kind: "dealer_order",
        id: "id",
    },
    SubjectDef {
        action: "dealers.assign",
        kind: "dealer_lead",
        id: "id",
    },
    SubjectDef {
        action: "dealers.lead_answer",
        kind: "dealer_lead",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "dealers.dealers",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The dealers, a page at a time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: Filter = read(input)?;
                    out(&cards::list(ctx.handle(), page, filter.include_archived).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.dealer",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One dealer: its card, its link to a Yerly business and what it owes",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&view(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.partner_card",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A partner's dealer card, if it is a dealer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&cards::of_partner(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.directory",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Listed resellers, optionally one city. No map and no price",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let query: DirectoryQuery = read(input)?;
                    out(&directory::list(ctx.handle(), &query.city).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.reseller",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One listed reseller: its name, city and tier",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&directory::one(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.orders",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A dealer's orders through its link, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&orders::of_dealer(ctx.handle(), &at.id, page).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.mark",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark a partner as a dealer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&cards::mark(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "dealers.update",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a dealer's tier, territory, credit limit, note or listing, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: DealerChange = read(input)?;
                    ctx.remember(&cards::get(ctx.handle(), &change.id).await?);
                    out(&cards::update(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.archive",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Archive a dealer: its link answers nobody until it is restored",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&cards::get(ctx.handle(), &at.id).await?);
                    out(&cards::set_active(ctx.handle(), &at.id, at.version, false).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.restore",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a dealer back from the archive",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&cards::get(ctx.handle(), &at.id).await?);
                    out(&cards::set_active(ctx.handle(), &at.id, at.version, true).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.price",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One catalog price, at the version a change must name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&cards::price(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.catalog",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The products opened to the dealers, with their prices",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&cards::catalog(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "dealers.open_product",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a product to the dealers at a price before VAT",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let opening: Opening = read(input)?;
                    out(&cards::open(&ctx, opening).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.update_price",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a catalog price or its VAT rate, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: PriceChange = read(input)?;
                    ctx.remember(&cards::price(ctx.handle(), &change.id).await?);
                    out(&cards::change_price(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.close_product",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a product out of the dealers' catalog; its price is kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&cards::set_open(ctx.handle(), &at.id, at.version, false).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.reopen_product",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a product back in the dealers' catalog at its price",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&cards::set_open(ctx.handle(), &at.id, at.version, true).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.tiers",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The four tiers and what each takes off the catalog price",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let tiers = cards::tiers(ctx.handle()).await?;
                    let mut body = serde_json::Map::new();
                    body.insert(
                        "tiers".into(),
                        serde_json::to_value(&tiers)
                            .map_err(|_| AppError::internal("action.bad_output"))?,
                    );
                    // Each tier at its own path, so the screen can edit that
                    // row at the version it read.
                    for tier in &tiers {
                        body.insert(
                            tier.id.clone(),
                            serde_json::to_value(tier)
                                .map_err(|_| AppError::internal("action.bad_output"))?,
                        );
                    }
                    Ok(serde_json::Value::Object(body))
                })
            },
        },
        ActionDef {
            name: "dealers.set_tier",
            permission: "dealers.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "What a tier takes off the catalog price, 0 to 100 per cent",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: TierChange = read(input)?;
                    let tiers = cards::set_tier(ctx.handle(), change.clone()).await?;
                    let set = tiers
                        .iter()
                        .find(|tier| tier.id == change.id.trim().to_lowercase())
                        .cloned();
                    out(&serde_json::json!({
                        "id": set.as_ref().map(|tier| tier.id.clone()),
                        "discount": set.map(|tier| tier.discount),
                        "tiers": tiers,
                    }))
                })
            },
        },
        ActionDef {
            name: "dealers.brand",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What the business writes for its dealers on its brand page",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&cards::brand(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "dealers.set_brand",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write the brand page's text for the dealers, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: BrandChange = read(input)?;
                    out(&cards::set_brand(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.invite",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An invitation for a dealer's Yerly business: a code good once for 72 hours, shown once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let now = ctx.now();
                    out(&links::invite(&ctx, &at.id, now).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.revoke",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "End a dealer's link: its key works no more",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let now = ctx.now();
                    links::revoke(&ctx, &at.id, now).await?;
                    out(&serde_json::json!({ "id": at.id }))
                })
            },
        },
        ActionDef {
            name: "dealers.claim",
            // The door's, as the machine: the claim names no person.
            permission: "dealers.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A Yerly business claims an invitation and is given its link's key (the dealer door only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let claim: Claim = read(input)?;
                    let now = ctx.now();
                    out(&links::claim(&ctx, claim, now).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.place_order",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A dealer orders through its link, priced here (the dealer door only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let order: NewOrder = read(input)?;
                    let caller = caller(&ctx).await?;
                    out(&orders::place(&ctx, &caller, order).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.order_made",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The sales order a dealer's order became (the dealer door only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made: Made = read(input)?;
                    let caller = caller(&ctx).await?;
                    out(&orders::made(&ctx, &caller, &made.id, &made.sales_order).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.order_failed",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A dealer's order no sales order could be made of (the dealer door only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let caller = caller(&ctx).await?;
                    orders::failed(&ctx, &caller, &at.id).await?;
                    out(&serde_json::json!({ "id": at.id }))
                })
            },
        },
        ActionDef {
            name: "dealers.assign",
            permission: "dealers.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Offer a website lead to the reseller its place names, or to one a person names",
            personal: &["country", "city", "province"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let body: AssignIn = read(input)?;
                    let named = body
                        .dealer
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty());
                    let made: Assignment = match named {
                        Some(dealer) => {
                            assign::manual(
                                ctx.handle(),
                                &body.lead,
                                dealer,
                                body.country,
                                body.city,
                                body.province,
                            )
                            .await?
                        }
                        None => {
                            assign::by_place(
                                ctx.handle(),
                                &body.lead,
                                body.country,
                                body.city,
                                body.province,
                            )
                            .await?
                        }
                    };
                    out(&made)
                })
            },
        },
        ActionDef {
            name: "dealers.lead",
            permission: "dealers.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The reseller a website lead was offered to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&assign::of_lead(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.lead_offers",
            permission: "dealers.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The leads offered to the reseller signed in at the portal",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let _: serde_json::Value = input;
                    let reseller = assign::portal_reseller(ctx.principal())?;
                    out(&assign::offers(ctx.handle(), &reseller).await?)
                })
            },
        },
        ActionDef {
            name: "dealers.lead_answer",
            permission: "dealers.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The reseller accepts or declines the lead they were offered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let body: LeadAnswer = read(input)?;
                    let reseller = assign::portal_reseller(ctx.principal())?;
                    out(&assign::answer(
                        ctx.handle(),
                        &reseller,
                        &body.id,
                        body.version,
                        body.accept,
                    )
                    .await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[("dealers.assign", "lead", "crm_lead")],
        current: &[
            "dealers.claim",
            "dealers.mark",
            "dealers.open_product",
            "dealers.place_order",
            "dealers.set_brand",
            "dealers.set_tier",
        ],
    };
