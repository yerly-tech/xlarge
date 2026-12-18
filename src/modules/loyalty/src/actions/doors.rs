//! The door: the seed, the subjects and the action definitions.

use super::{
    add_program, add_reward, add_rule, apply, card, card_by_code, cards, change_program, code,
    codes, earn, history, issue_card, issue_code, programs, redeem_reward, rewards, rules, top_up,
};
use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{
    Apply, ByCode, ById, CardFilter, CodeFilter, Earn, Filter, NewCard, NewCode, NewProgram,
    NewReward, NewRule, ProgramChange, RedeemReward, TopUp,
};

/// A workspace's first program and one reward, so a card can be issued and a
/// code written without somebody inventing a program first.
pub async fn seed(handle: &Handle) -> Result<usize> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM loyalty_program WHERE {READ_IN} ORDER BY id LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    if !found.is_empty() {
        return Ok(0);
    }
    let program = add_program(
        handle,
        NewProgram {
            code: "POINTS".into(),
            name: "Points".into(),
            kind: "points".into(),
            points_per_kurus: Some(Decimal::from_str_exact("0.01").unwrap_or(Decimal::ZERO)),
            percent: None,
            buy_qty: None,
            get_qty: None,
            product: None,
        },
    )
    .await?;
    add_reward(
        handle,
        NewReward {
            program: program.id,
            name: "A small reward".into(),
            kind: "discount".into(),
            points_cost: 100,
            percent: Some(Decimal::from(10)),
            amount_kurus: None,
            product: None,
        },
    )
    .await?;
    Ok(2)
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "loyalty.add_program",
        kind: "loyalty_program",
        id: "id",
    },
    SubjectDef {
        action: "loyalty.change_program",
        kind: "loyalty_program",
        id: "id",
    },
    SubjectDef {
        action: "loyalty.issue_card",
        kind: "loyalty_card",
        id: "id",
    },
    SubjectDef {
        action: "loyalty.top_up",
        kind: "loyalty_card",
        id: "id",
    },
    SubjectDef {
        action: "loyalty.issue_code",
        kind: "loyalty_code",
        id: "id",
    },
    SubjectDef {
        action: "loyalty.apply",
        kind: "loyalty_redemption",
        id: "code",
    },
    SubjectDef {
        action: "loyalty.earn",
        kind: "loyalty_card",
        id: "id",
    },
    SubjectDef {
        action: "loyalty.redeem_reward",
        kind: "loyalty_card",
        id: "card",
    },
];

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

use xlarge_platform::wire::read;

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "loyalty.programs",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A page of loyalty programs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: Filter = read(input)?;
                    out(&programs(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.add_program",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a loyalty program",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewProgram = read(input)?;
                    out(&add_program(ctx.handle(), new).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.change_program",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Rename a program or put it away, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: ProgramChange = read(input)?;
                    out(&change_program(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.rules",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A page of a program's rules",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: Filter = read(input)?;
                    out(&rules(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.add_rule",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a rule to a program",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewRule = read(input)?;
                    out(&add_rule(ctx.handle(), new).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.rewards",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A page of rewards",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: Filter = read(input)?;
                    out(&rewards(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.add_reward",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a reward to a program",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewReward = read(input)?;
                    out(&add_reward(ctx.handle(), new).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.cards",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A page of loyalty cards",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: CardFilter = read(input)?;
                    out(&cards(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.card",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One loyalty card by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&card(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.card_by_code",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One loyalty card by the code a customer presents",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ByCode = read(input)?;
                    out(&card_by_code(ctx.handle(), &at.code).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.issue_card",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Issue a points card, a gift card or an e-wallet",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewCard = read(input)?;
                    let by = ctx.principal().user.clone();
                    out(&issue_card(ctx.handle(), new, Some(&by)).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.top_up",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Top up a gift card or an e-wallet, in whole minor currency units",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let top: TopUp = read(input)?;
                    let by = ctx.principal().user.clone();
                    out(&top_up(ctx.handle(), top, Some(&by)).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.codes",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A page of loyalty codes",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: CodeFilter = read(input)?;
                    out(&codes(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.code",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One loyalty code by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&code(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.issue_code",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Issue a code, once or as often as it says",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewCode = read(input)?;
                    out(&issue_code(ctx.handle(), new).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.history",
            permission: "loyalty.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What happened to a card or a code, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: Filter = read(input)?;
                    out(&history(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.apply",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Present a code or a balance card on a quote, an order or a till sale",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // The till's form sends the sale it is open on as `id`.
                    // A caller that already named the document is left as it
                    // was. `id` and `version` are the screen's, not Apply's.
                    let mut input = input;
                    if let Some(object) = input.as_object_mut() {
                        let named = object
                            .get("document")
                            .and_then(|value| value.as_str())
                            .is_some_and(|text| !text.is_empty());
                        if !named {
                            let id = object
                                .get("id")
                                .and_then(|value| value.as_str())
                                .filter(|text| !text.is_empty())
                                .map(str::to_string);
                            if let Some(id) = id {
                                object.insert("document".into(), serde_json::Value::String(id));
                                let kind = object
                                    .get("documentKind")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or("");
                                if kind.is_empty() {
                                    object.insert(
                                        "documentKind".into(),
                                        serde_json::Value::String("sale".into()),
                                    );
                                }
                            }
                        }
                        object.remove("id");
                        object.remove("version");
                    }
                    let asked: Apply = read(input)?;
                    out(&apply(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.earn",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a points card what a document earned it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Earn = read(input)?;
                    out(&earn(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "loyalty.redeem_reward",
            permission: "loyalty.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Spend a card's points on one of the program's rewards",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let take: RedeemReward = read(input)?;
                    out(&redeem_reward(&ctx, take).await?)
                })
            },
        },
    ]
}
