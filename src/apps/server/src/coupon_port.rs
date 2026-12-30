//! Wires loyalty into the coupon port the shop owns (ADR 0050).
//!
//! Loyalty's published apply spends a code only on a quote, a sales order or
//! a till sale, inside its own transaction. The shop order is none of those,
//! and loyalty publishes no statement a caller can run beside its own write.
//! This host reads a code through loyalty's public functions, and the spend
//! it returns is the same update loyalty uses: a single-use code's `used_on`,
//! a gift card's balance, and one history row. A redemption row is not
//! written. Loyalty's redemption only allows a quote, an order or a sale, so
//! a shop order cannot be one until loyalty says so.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use xlarge_module_website::coupon::{CouponBook, Quoted};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

struct Loyalty;

/// A price in major units to whole minor units of a currency that has `places`.
fn minor_of(major: Decimal, places: u32) -> Result<i64> {
    10_i64
        .checked_pow(places)
        .and_then(|scale| major.checked_mul(Decimal::from(scale)))
        .and_then(|minor| {
            minor
                .round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
                .to_i64()
        })
        .ok_or_else(|| AppError::new("website.cart.too_much"))
}

/// A percent of a whole-minor-unit amount, half up, as whole minor units.
fn percent_off(goods_kurus: i64, percent: Decimal) -> Result<i64> {
    let raw = Decimal::from(goods_kurus) * percent / Decimal::ONE_HUNDRED;
    raw.round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
        .to_i64()
        .ok_or_else(|| AppError::new("website.cart.too_much"))
}

fn refuse(code: &str) -> AppError {
    AppError::new(code).on_field("code")
}

fn hold(
    code: &str,
    amount: i64,
    single: bool,
    code_id: &str,
    card_id: &str,
    version: i64,
    program: &str,
) -> Quoted {
    Quoted {
        code: code.to_string(),
        amount_kurus: amount,
        single,
        code_id: code_id.to_string(),
        card_id: card_id.to_string(),
        card_version: version,
        program_id: program.to_string(),
    }
}

async fn from_code(handle: &Handle, text: &str, goods: i64, places: u32) -> Result<Quoted> {
    let code = xlarge_module_loyalty::actions::code_by_text(handle, text).await?;
    if !code.active {
        return Err(refuse("website.coupon.inactive"));
    }
    if code.single_use && code.used_on.is_some() {
        return Err(refuse("website.coupon.used"));
    }
    let program = xlarge_module_loyalty::actions::program(handle, &code.program).await?;
    let amount = match program.kind.as_str() {
        "discount" => {
            let percent = code.percent.unwrap_or(program.percent);
            percent_off(goods, percent)?
        }
        "buy_x_get_y" => {
            let product = program
                .product
                .clone()
                .ok_or_else(|| refuse("website.coupon.no_product"))?;
            let (listed, _) = xlarge_module_sales::published::list_price(handle, &product).await?;
            let price = listed.ok_or_else(|| refuse("website.coupon.no_price"))?;
            let qty = Decimal::from(program.get_qty.max(1));
            minor_of(price * qty, places)?
        }
        _ => return Err(refuse("website.coupon.not_a_discount")),
    };
    let amount = amount.min(goods);
    if amount <= 0 {
        return Err(refuse("website.coupon.nothing"));
    }
    Ok(hold(
        &code.code,
        amount,
        code.single_use,
        &code.id,
        "",
        -1,
        &code.program,
    ))
}

async fn card_named(handle: &Handle, text: &str) -> Result<xlarge_module_loyalty::model::Card> {
    match xlarge_module_loyalty::actions::card_by_code(handle, text).await {
        Err(err) if err.code == "loyalty.no_such_card" => Err(refuse("website.coupon.unknown")),
        result => result,
    }
}

async fn from_card(handle: &Handle, text: &str, goods: i64) -> Result<Quoted> {
    let card = card_named(handle, text).await?;
    if !card.active {
        return Err(refuse("website.coupon.inactive"));
    }
    if !matches!(card.kind.as_str(), "gift_card" | "ewallet") {
        return Err(refuse("website.coupon.not_a_balance"));
    }
    let balance = card.balance_kurus;
    let amount = balance.min(goods);
    if amount <= 0 {
        return Err(refuse("website.coupon.empty"));
    }
    Ok(hold(
        &card.code,
        amount,
        false,
        "",
        &card.id,
        card.version,
        &card.program,
    ))
}

impl CouponBook for Loyalty {
    fn quote<'a>(
        &'a self,
        handle: &'a Handle,
        code: &'a str,
        goods_kurus: i64,
        places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Quoted>> + Send + 'a>> {
        Box::pin(async move {
            if goods_kurus <= 0 {
                return Err(refuse("website.coupon.nothing"));
            }
            let text = code.trim();
            if text.is_empty() || text.len() > 60 {
                return Err(refuse("website.coupon.unknown"));
            }
            match xlarge_module_loyalty::actions::code_by_text(handle, text).await {
                Ok(_) => from_code(handle, text, goods_kurus, places).await,
                Err(err) if err.code == "loyalty.no_such_code" => {
                    from_card(handle, text, goods_kurus).await
                }
                Err(err) => Err(err),
            }
        })
    }

    fn frozen<'a>(
        &'a self,
        handle: &'a Handle,
        code: &'a str,
        discount: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Quoted>> + Send + 'a>> {
        Box::pin(async move {
            match xlarge_module_loyalty::actions::code_by_text(handle, code).await {
                Ok(row) => Ok(hold(
                    &row.code,
                    discount,
                    row.single_use,
                    &row.id,
                    "",
                    -1,
                    &row.program,
                )),
                Err(err) if err.code == "loyalty.no_such_code" => {
                    let card = card_named(handle, code).await?;
                    Ok(hold(
                        &card.code,
                        discount,
                        false,
                        "",
                        &card.id,
                        card.version,
                        &card.program,
                    ))
                }
                Err(err) => Err(err),
            }
        })
    }

    fn spend_extra(&self) -> &'static str {
        "IF record::exists(type::record('loyalty_program', $program)) = false {
             THROW '{\"code\":\"website.coupon.stale\",\"field\":\"code\"}'
         };
         LET $spent = IF $code_id != '' AND $single THEN
             (UPDATE type::record('loyalty_code', $code_id) SET used_on = time::now(),
                 version = version + 1 WHERE used_on = NONE AND active = true AND single_use AND code = $code_text
             RETURN VALUE id)
         ELSE IF $code_id != '' THEN
             (SELECT VALUE id FROM type::record('loyalty_code', $code_id)
              WHERE active AND single_use = false AND code = $code_text)
         ELSE [1] END;
         IF array::len($spent) = 0 {
             THROW '{\"code\":\"website.coupon.used\",\"field\":\"code\"}'
         };
         LET $card_key = IF $card_id = '' THEN 'none' ELSE $card_id END;
         LET $lowered = (UPDATE type::record('loyalty_card', $card_key) SET
             balance_kurus = balance_kurus - $amount_int, version = version + 1
         WHERE $card_id != '' AND active AND kind IN ['gift_card','ewallet'] AND code = $code_text
             AND ($paid OR version = $card_version) AND balance_kurus >= $amount_int
         RETURN VALUE id);
         IF $card_id != '' AND array::len($lowered) = 0 {
             THROW '{\"code\":\"website.coupon.stale\",\"field\":\"code\"}'
         };
         CREATE loyalty_history SET
             program = type::record('loyalty_program', $program),
             code = IF $code_id = '' THEN NONE ELSE type::record('loyalty_code', $code_id) END,
             card = IF $card_id = '' THEN NONE ELSE type::record('loyalty_card', $card_id) END,
             kind = 'redeem', points = 0, amount_kurus = $amount_int,
             document = $id;"
    }
}

static BOOK: Loyalty = Loyalty;

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_website::coupon::wire(&BOOK);
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;
    use serde_json::json;
    use xlarge_module_loyalty::model::{NewCard, NewCode, NewProgram};
    use xlarge_module_website::coupon;
    use xlarge_platform::context::Ctx;
    use xlarge_platform::db::{Db, Handle, TenantId};
    use xlarge_platform::error::Result;
    use xlarge_platform::files::Store;
    use xlarge_platform::tenant::{self, NewTenant};

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    async fn workspace() -> Result<(Db, Handle, Ctx)> {
        let db = Db::in_memory().await?;
        tenant::create(
            &db,
            NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        xlarge_platform::identity::migrate(&handle).await?;
        xlarge_module_uom::migrate(&handle).await?;
        xlarge_module_uom::actions::seed(&handle).await?;
        xlarge_module_tax::migrate(&handle).await?;
        xlarge_module_tax::actions::seed(&handle).await?;
        xlarge_module_currency::migrate(&handle).await?;
        xlarge_module_currency::actions::seed(&handle).await?;
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_sales::migrate(&handle).await?;
        xlarge_module_sales::extend(&handle).await?;
        xlarge_module_loyalty::migrate(&handle).await?;
        xlarge_module_website::migrate(&handle).await?;
        super::wire();
        for module in crate::workspace::given(&crate::modules::manifests()?, &["loyalty".into()]) {
            xlarge_platform::entitlement::grant(&db, "acme", &module, None, None).await?;
        }
        let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
        Ok((db, handle, ctx))
    }

    async fn program(handle: &Handle, kind: &str, product: Option<String>) -> Result<String> {
        let made = xlarge_module_loyalty::actions::add_program(
            handle,
            NewProgram {
                code: kind.to_uppercase(),
                name: kind.into(),
                kind: kind.into(),
                points_per_kurus: None,
                percent: Some(d("10")),
                buy_qty: Some(2),
                get_qty: Some(1),
                product,
            },
        )
        .await?;
        Ok(made.id)
    }

    #[tokio::test]
    async fn a_discount_a_gift_card_and_a_free_item_quote_and_a_bad_code_says_why() -> Result<()> {
        let (_db, handle, ctx) = workspace().await?;
        let discount = program(&handle, "discount", None).await?;
        xlarge_module_loyalty::actions::issue_code(
            &handle,
            NewCode {
                code: "WELCOME10".into(),
                program: discount,
                partner: None,
                percent: None,
                single_use: true,
            },
        )
        .await?;
        let quoted = coupon::quote(&ctx, "welcome10", 10_000, 2).await?;
        assert_eq!(quoted.amount_kurus, 1000, "ten per cent of 100.00");
        assert!(quoted.single);
        assert_eq!(quoted.code, "WELCOME10");

        let gift = program(&handle, "gift_card", None).await?;
        xlarge_module_loyalty::actions::issue_card(
            &handle,
            NewCard {
                code: "GIFT-1".into(),
                program: gift.clone(),
                partner: None,
                kind: Some("gift_card".into()),
                points: None,
                balance_kurus: Some(1500),
            },
            None,
        )
        .await?;
        let card = coupon::quote(&ctx, "gift-1", 10_000, 2).await?;
        assert_eq!(card.amount_kurus, 1500, "the whole balance, in kurus");
        assert!(!card.card_id.is_empty());

        let product = xlarge_module_products::actions::create(
            &handle,
            serde_json::from_value(
                json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" }),
            )
            .expect("a product"),
        )
        .await?;
        xlarge_module_sales::actions::set_price(
            &ctx,
            serde_json::from_value(json!({
                "id": format!("product:{}", product.id),
                "price": "25",
                "vat": "KDV20"
            }))
            .expect("a price"),
        )
        .await?;
        let free = program(&handle, "buy_x_get_y", Some(product.id.clone())).await?;
        xlarge_module_loyalty::actions::issue_code(
            &handle,
            NewCode {
                code: "FREE".into(),
                program: free,
                partner: None,
                percent: None,
                single_use: false,
            },
        )
        .await?;
        let item = coupon::quote(&ctx, "FREE", 10_000, 2).await?;
        assert_eq!(item.amount_kurus, 2500, "one at the list price of 25.00");
        assert!(!item.single);
        let yen = coupon::quote(&ctx, "FREE", 10_000, 0).await?;
        assert_eq!(yen.amount_kurus, 25, "the same price in yen");
        let dinars = coupon::quote(&ctx, "FREE", 100_000, 3).await?;
        assert_eq!(dinars.amount_kurus, 25_000, "and in dinars");

        let points = program(&handle, "points", None).await?;
        xlarge_module_loyalty::actions::issue_code(
            &handle,
            NewCode {
                code: "POINTS".into(),
                program: points,
                partner: None,
                percent: None,
                single_use: true,
            },
        )
        .await?;
        let not_discount = coupon::quote(&ctx, "POINTS", 10_000, 2)
            .await
            .expect_err("points are not a discount");
        assert_eq!(not_discount.code, "website.coupon.not_a_discount");
        let missing = coupon::quote(&ctx, "NOPE", 10_000, 2)
            .await
            .expect_err("unknown");
        assert_eq!(missing.code, "website.coupon.unknown");
        let _ = gift;
        Ok(())
    }

    #[tokio::test]
    async fn a_thrown_spend_leaves_the_code_unused() -> Result<()> {
        let (_db, handle, ctx) = workspace().await?;
        let discount = program(&handle, "discount", None).await?;
        let issued = xlarge_module_loyalty::actions::issue_code(
            &handle,
            NewCode {
                code: "ONCE".into(),
                program: discount.clone(),
                partner: None,
                percent: None,
                single_use: true,
            },
        )
        .await?;
        let quoted = coupon::quote(&ctx, "ONCE", 5000, 2).await?;
        let body = format!(
            "{} THROW '{{\"code\":\"website.coupon.refused\",\"field\":\"code\"}}';",
            coupon::spend_extra()
        );
        let refused = handle
            .guarded(body)
            .bind("code_id", quoted.code_id.clone())
            .bind("card_id", quoted.card_id.clone())
            .bind("card_version", quoted.card_version)
            .bind("single", quoted.single)
            .bind("program", quoted.program_id.clone())
            .bind("amount", "5.00")
            .bind("amount_int", quoted.amount_kurus)
            .bind("code_text", quoted.code.clone())
            .bind("id", "order-1")
            .run()
            .await;
        let err = match refused {
            Err(err) => err,
            Ok(_) => panic!("the throw rolls the spend back"),
        };
        assert_eq!(err.code, "website.coupon.refused");
        let still = xlarge_module_loyalty::actions::code(&handle, &issued.id).await?;
        assert!(still.used_on.is_none(), "the spend rolled back");
        let spent = handle
            .guarded(coupon::spend_extra().to_string())
            .bind("code_id", quoted.code_id)
            .bind("card_id", quoted.card_id)
            .bind("card_version", quoted.card_version)
            .bind("single", true)
            .bind("program", discount)
            .bind("amount", "5.00")
            .bind("amount_int", quoted.amount_kurus)
            .bind("code_text", "ONCE")
            .bind("id", "order-1")
            .run()
            .await;
        assert!(spent.is_ok(), "the same statement spends when it commits");
        let used = xlarge_module_loyalty::actions::code(&handle, &issued.id).await?;
        assert!(used.used_on.is_some());
        let second = coupon::quote(&ctx, "ONCE", 5000, 2)
            .await
            .expect_err("spent");
        assert_eq!(second.code, "website.coupon.used");
        Ok(())
    }
}
