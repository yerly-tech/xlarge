//! Applying to a document: a code or a balance card discounts it, a points
//! card earns on it, and a reward is spent.

use super::cards::{card_in_company, code_in_company};
use super::{EWALLET, GIFT_CARD, POINTS, REWARD_FIELDS, bare, card, percent_of_minor, program};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use xlarge_module_sales::published::minor_of;

use crate::model::{Applied, Apply, Card, Earn, RedeemReward, Reward, RewardTaken};

/// What a document comes to, through the module that owns it.
async fn gross_of(ctx: &Ctx, kind: &str, document: &str) -> Result<Option<Decimal>> {
    match kind {
        "quote" | "order" => {
            xlarge_module_sales::published::document_gross(ctx.handle(), kind, document).await
        }
        "sale" => xlarge_module_pos::published::document_gross(ctx, document).await,
        _ => Err(AppError::new("loyalty.bad_document_kind").on_field("document_kind")),
    }
}

/// How many minor units the document's currency declares: the places a gross
/// is converted at before points or a discount are computed (spec 200).
async fn places_of(ctx: &Ctx, kind: &str, document: &str) -> Result<u32> {
    match kind {
        "quote" | "order" => {
            let places =
                xlarge_module_sales::published::document_places(ctx.handle(), kind, document)
                    .await?;
            Ok(places.unwrap_or(2))
        }
        "sale" => xlarge_module_pos::published::document_places(ctx, document).await,
        _ => Ok(2),
    }
}

/// The company a document is in, which everything here asks first. A counter
/// sale is the till's: where the workspace has no till, or this server holds
/// it back, the sale is refused before any of the till's tables is read.
pub(crate) async fn document_company(
    ctx: &Ctx,
    kind: &str,
    document: &str,
) -> Result<Option<String>> {
    match kind {
        "sale" if !ctx.workspace_has("pos") => {
            Err(AppError::forbidden("entitlement.not_enabled").with("module", "pos"))
        }
        "quote" | "order" => {
            xlarge_module_sales::published::document_company(ctx.handle(), kind, document).await
        }
        "sale" => xlarge_module_pos::published::document_company(ctx, document).await,
        _ => Err(AppError::new("loyalty.bad_document_kind").on_field("document_kind")),
    }
}

/// The document's own module writes the discount. Loyalty runs that statement
/// inside the transaction that spends the code, so a refusal rolls the spend
/// back (spec 178, A54).
fn discount_of(kind: &str) -> Result<(&'static str, &'static str)> {
    match kind {
        "quote" | "order" => {
            let Some(statement) = xlarge_module_sales::published::loyalty_discount_statement(kind)
            else {
                return Err(AppError::new("loyalty.bad_document_kind").on_field("document_kind"));
            };
            Ok((statement, "sales.loyalty_only_on_a_draft"))
        }
        "sale" => Ok((
            xlarge_module_pos::published::loyalty_discount_statement(),
            "pos.loyalty_only_on_a_draft",
        )),
        _ => Err(AppError::new("loyalty.bad_document_kind").on_field("document_kind")),
    }
}

/// Present a code, a gift card or an e-wallet on a quote, an order or a till
/// sale. The discount, the spend and the redemption are one transaction.
pub async fn apply(ctx: &Ctx, input: Apply) -> Result<Applied> {
    let handle = ctx.handle();
    let kind = input.document_kind.trim().to_lowercase();
    if !["quote", "order", "sale"].contains(&kind.as_str()) {
        return Err(AppError::new("loyalty.bad_document_kind").on_field("document_kind"));
    }
    let company_id = document_company(ctx, &kind, &input.document)
        .await?
        .ok_or_else(|| AppError::not_found("loyalty.no_such_document").on_field("document"))?;
    if kind == "sale" {
        // The discount is written on the till's sale.
        ctx.refuse_read_only("pos", "loyalty.apply")?;
    }
    company::write_company(handle, Some(&company_id))?;
    let before = gross_of(ctx, &kind, &input.document)
        .await?
        .ok_or_else(|| AppError::not_found("loyalty.no_such_document").on_field("document"))?;
    let places = places_of(ctx, &kind, &input.document).await?;
    let before_minor = minor_of(before, places)?;
    if before_minor <= 0 {
        return Err(AppError::new("loyalty.nothing_to_discount").on_field("document"));
    }

    // A code first, then a card: a customer reads one string either way. Only
    // the document's own company may supply the balance.
    let code = code_in_company(handle, &input.code, Some(&company_id))
        .await
        .ok();
    let card = if code.is_none() {
        Some(card_in_company(handle, &input.code, Some(&company_id)).await?)
    } else {
        None
    };

    let (amount, points_used, balance_after) = if let Some(code) = &code {
        if !code.active {
            return Err(AppError::new("loyalty.code_inactive").on_field("code"));
        }
        if code.single_use && code.used_on.is_some() {
            return Err(AppError::new("loyalty.code_used").on_field("code"));
        }
        let program = program(handle, &code.program).await?;
        let amount = match program.kind.as_str() {
            "discount" => {
                let percent = code.percent.unwrap_or(program.percent);
                percent_of_minor(before_minor, percent)?
            }
            "buy_x_get_y" => {
                let product = program
                    .product
                    .clone()
                    .ok_or_else(|| AppError::new("loyalty.no_product").on_field("code"))?;
                let (listed, _) =
                    xlarge_module_sales::published::list_price(handle, &product).await?;
                let price =
                    listed.ok_or_else(|| AppError::new("loyalty.no_price").on_field("code"))?;
                let qty = Decimal::from(program.get_qty.max(1));
                minor_of(xlarge_platform::formula::multiply(price, qty)?, places)?
            }
            _ => return Err(AppError::new("loyalty.code_is_not_a_discount").on_field("code")),
        };
        let amount = amount.min(before_minor);
        if amount <= 0 {
            return Err(AppError::new("loyalty.nothing_to_discount").on_field("code"));
        }
        (amount, 0, 0)
    } else {
        let card = card.as_ref().expect("one of the two was found");
        if !card.active {
            return Err(AppError::new("loyalty.card_inactive").on_field("code"));
        }
        if !matches!(card.kind.as_str(), GIFT_CARD | EWALLET) {
            return Err(AppError::new("loyalty.card_is_not_a_balance").on_field("code"));
        }
        let wanted = input.amount_kurus.unwrap_or(card.balance_kurus);
        let amount = wanted.min(card.balance_kurus).min(before_minor);
        if amount <= 0 {
            return Err(AppError::new("loyalty.balance_empty").on_field("code"));
        }
        (amount, 0, card.balance_kurus - amount)
    };

    // Spent, lowered and discounted together. The document's statement comes
    // from the module that owns it. A refusal there rolls the spend back, so
    // a sent quote cannot use a single-use code up.
    let (discount, _) = discount_of(&kind)?;
    let by = ctx.principal().user.clone();
    let subject = match &code {
        Some(code) => code.id.clone(),
        None => card
            .as_ref()
            .map(|card| card.id.clone())
            .unwrap_or_default(),
    };
    let code_id = code
        .as_ref()
        .map(|code| code.id.clone())
        .unwrap_or_default();
    let card_id = card
        .as_ref()
        .map(|card| card.id.clone())
        .unwrap_or_default();
    let program_id = match &code {
        Some(code) => code.program.clone(),
        None => card
            .as_ref()
            .map(|card| card.program.clone())
            .unwrap_or_default(),
    };
    let card_version = card.as_ref().map(|card| card.version).unwrap_or(-1);
    let single = code.as_ref().is_some_and(|code| code.single_use);
    // Each piece is this module's own text, except `discount`, which is one of
    // the three fixed statements the document's module publishes. The amount
    // and the document are bound.
    const SPEND: &str = "LET $spent = IF $code != '' AND $single THEN
             (UPDATE type::record('loyalty_code', $code) SET used_on = time::now(),
                 version = version + 1 WHERE used_on = NONE AND active = true
             RETURN VALUE id)
         ELSE [1] END;
         IF array::len($spent) = 0 {
             THROW '{\"code\":\"loyalty.code_used\",\"field\":\"code\"}'
         };";
    const LOWER: &str = "LET $lowered = (UPDATE type::record('loyalty_card', $card) SET
             balance_kurus = balance_kurus - $amount, version = version + 1
         WHERE version = $card_version AND balance_kurus >= $amount
         RETURN VALUE id);
         IF array::len($lowered) = 0 {
             THROW '{\"code\":\"loyalty.stale\",\"field\":\"version\"}'
         };";
    const OPEN: &str = "LET $priced = (";
    const CLOSE_SALES: &str = "); IF array::len($priced) = 0 { \
         THROW '{\"code\":\"sales.loyalty_only_on_a_draft\",\"field\":\"document\"}' };";
    const CLOSE_POS: &str = "); IF array::len($priced) = 0 { \
         THROW '{\"code\":\"pos.loyalty_only_on_a_draft\",\"field\":\"document\"}' };";
    const RECORD: &str = "CREATE loyalty_redemption SET
             company = type::record('company', $company),
             subject = $subject,
             code = IF $code = '' THEN NONE ELSE type::record('loyalty_code', $code) END,
             card = IF $card = '' THEN NONE ELSE type::record('loyalty_card', $card) END,
             document_kind = $document_kind, document = $document,
             amount_kurus = $amount, points = $points,
             by = type::record('app_user', $by);
         CREATE loyalty_history SET
             company = type::record('company', $company),
             program = type::record('loyalty_program', $program),
             code = IF $code = '' THEN NONE ELSE type::record('loyalty_code', $code) END,
             card = IF $card = '' THEN NONE ELSE type::record('loyalty_card', $card) END,
             kind = 'redeem', points = $points, amount_kurus = $amount,
             document_kind = $document_kind, document = $document,
             by = type::record('app_user', $by);";
    let pending = if card_id.is_empty() {
        if kind == "sale" {
            handle.guarded(format!("{SPEND}{OPEN}{discount}{CLOSE_POS}{RECORD}"))
        } else {
            handle.guarded(format!("{SPEND}{OPEN}{discount}{CLOSE_SALES}{RECORD}"))
        }
    } else if kind == "sale" {
        handle.guarded(format!("{SPEND}{LOWER}{OPEN}{discount}{CLOSE_POS}{RECORD}"))
    } else {
        handle.guarded(format!(
            "{SPEND}{LOWER}{OPEN}{discount}{CLOSE_SALES}{RECORD}"
        ))
    };
    pending
        .bind("company", company_id)
        .bind("code", code_id)
        .bind("card", card_id)
        .bind("card_version", card_version)
        .bind("single", single)
        .bind("subject", subject)
        .bind("document_kind", kind.clone())
        .bind("document", input.document.clone())
        .bind("amount", amount)
        .bind("points", points_used)
        .bind("program", program_id)
        .bind("by", by)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::new("loyalty.already_redeemed").on_field("document")
            } else {
                err
            }
        })?;
    let after = gross_of(ctx, &kind, &input.document)
        .await?
        .ok_or_else(|| AppError::not_found("loyalty.no_such_document").on_field("document"))?;

    Ok(Applied {
        code: input.code.trim().to_uppercase(),
        document_kind: kind,
        document: input.document,
        gross_before: before,
        gross_after: after,
        amount_kurus: amount,
        points_used,
        balance_kurus: balance_after,
    })
}

/// Earn points on a document for the card a customer carries. A card of
/// another kind earns nothing.
pub async fn earn(ctx: &Ctx, input: Earn) -> Result<Card> {
    let handle = ctx.handle();
    let kind = input.document_kind.trim().to_lowercase();
    let company_id = document_company(ctx, &kind, &input.document)
        .await?
        .ok_or_else(|| AppError::not_found("loyalty.no_such_document").on_field("document"))?;
    company::write_company(handle, Some(&company_id))?;
    let card = card_in_company(handle, &input.card, Some(&company_id)).await?;
    if !card.active || card.kind != POINTS {
        return Err(AppError::new("loyalty.card_earns_no_points").on_field("card"));
    }
    let gross = gross_of(ctx, &kind, &input.document)
        .await?
        .ok_or_else(|| AppError::not_found("loyalty.no_such_document").on_field("document"))?;
    let places = places_of(ctx, &kind, &input.document).await?;
    let program = program(handle, &card.program).await?;
    // The gross is converted once to whole minor units at the document's
    // places, then multiplied by the points-per-kurus rate. A fraction of a
    // point is not given: down, toward zero, points are a count. A product
    // that does not fit is refused, not stored as nought (spec 200).
    let earned = match xlarge_platform::money::Rounding::Down
        .apply(
            Decimal::from(minor_of(gross, places)?) * program.points_per_kurus,
            0,
        )
        .to_i64()
    {
        Some(points) => points.max(0),
        None => return Err(AppError::new("loyalty.points_overflow").on_field("card")),
    };
    if earned > 0 {
        let by = ctx.principal().user.clone();
        // The same card and document earn once. The look and the add are one
        // transaction, so a retry finds the row the first one wrote.
        handle
            .guarded(
                "LET $already = (SELECT VALUE id FROM loyalty_history
                     WHERE card = type::record('loyalty_card', $id) AND kind = 'earn'
                       AND document_kind = $document_kind AND document = $document
                     ORDER BY id LIMIT 1);
                 IF array::len($already) = 0 {
                     UPDATE type::record('loyalty_card', $id) SET
                         points = points + $points, version = version + 1;
                     CREATE loyalty_history SET
                         company = type::record('company', $company),
                         program = type::record('loyalty_program', $program),
                         card = type::record('loyalty_card', $id), kind = 'earn',
                         points = $points, document_kind = $document_kind,
                         document = $document, by = type::record('app_user', $by);
                 };",
            )
            .bind("id", card.id.clone())
            .bind("company", company_id)
            .bind("points", earned)
            .bind("program", card.program.clone())
            .bind("document_kind", kind)
            .bind("document", input.document)
            .bind("by", by)
            .run()
            .await?;
    }
    crate::actions::card(handle, &card.id).await
}

/// Spend a reward's points on a card.
pub async fn redeem_reward(ctx: &Ctx, input: RedeemReward) -> Result<RewardTaken> {
    let handle = ctx.handle();
    let card = card(handle, &input.card).await?;
    let reward = reward(handle, &input.reward).await?;
    if !reward.active {
        return Err(AppError::new("loyalty.reward_inactive").on_field("reward"));
    }
    if bare(&reward.program) != bare(&card.program) {
        return Err(AppError::new("loyalty.wrong_program").on_field("reward"));
    }
    let program = program(handle, &reward.program).await?;
    let company_id = company::write_company(handle, Some(&program.company))?;
    if card.points < reward.points_cost {
        return Err(AppError::new("loyalty.not_enough_points")
            .with("points", card.points)
            .with("needed", reward.points_cost)
            .on_field("card"));
    }
    let by = ctx.principal().user.clone();
    handle
        .guarded(
            "LET $spent = (UPDATE type::record('loyalty_card', $id) SET
                 points = points - $cost, version = version + 1
             WHERE points >= $cost RETURN VALUE id);
             IF array::len($spent) = 0 {
                 THROW '{\"code\":\"loyalty.not_enough_points\",\"field\":\"card\"}'
             };
             CREATE loyalty_history SET
                 company = type::record('company', $company),
                 program = type::record('loyalty_program', $program),
                 card = type::record('loyalty_card', $id), kind = 'redeem',
                 points = $cost, by = type::record('app_user', $by);",
        )
        .bind("id", card.id.clone())
        .bind("company", company_id)
        .bind("cost", reward.points_cost)
        .bind("program", reward.program.clone())
        .bind("by", by)
        .run()
        .await?;
    Ok(RewardTaken {
        reward: reward.id,
        card: card.id,
        points: reward.points_cost,
        kind: reward.kind,
        percent: reward.percent,
        amount_kurus: reward.amount_kurus,
        product: reward.product,
    })
}

pub async fn reward(handle: &Handle, id: &str) -> Result<Reward> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {REWARD_FIELDS} FROM type::record('loyalty_reward', $id)
             WHERE {READ_IN}"
        ))
        .bind(("id", bare(id).to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Reward> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("loyalty.no_such_reward").on_field("reward"))
}
