//! Buying credits through the payment engine (spec 192, the `iap` row): a
//! package has one price in whole minor currency units, a done payment fills the wallet once,
//! and a package nobody names is refused.

use xlarge_module_payment::credits::{self, Buy};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn ready() -> Result<(Handle, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-17T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: Some("TRY".into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_platform::plan::keep(
        &db,
        "acme",
        xlarge_platform::plan::Draft {
            plan: "standart".into(),
            paid_until: None,
            kept_app: None,
            grandfathered: false,
            trial_started: Some("2026-01-01".into()),
            trial_ends: Some("2099-01-01".into()),
            language: Some("en".into()),
            readonly_until: None,
            warned_23: false,
            warned_28: false,
        },
    )
    .await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((handle, ctx))
}

async fn demo_on(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE type::record('payment_provider', 'demo') SET kind = 'demo',
                 enabled = true, live = false;",
        )
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check()
        .map_err(xlarge_platform::AppError::from)?;
    Ok(())
}

#[tokio::test]
async fn credit_choices_require_a_usable_provider() -> Result<()> {
    use serde_json::json;
    let (handle, ctx) = ready().await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/credits.toml"))
        .expect("valid screen");
    let read = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == screen.query.as_ref().expect("registered action").action)
        .expect("registered action");
    let field = |id: &str| {
        screen
            .components
            .iter()
            .find(|c| c.id == id)
            .expect("registered action")
    };
    assert_eq!(
        field("provider").properties["input"].as_str(),
        Some("choice")
    );
    handle.conn().query("CREATE type::record('payment_provider', 'transfer') SET kind='transfer',enabled=true,live=false;").await.map_err(xlarge_platform::AppError::from)?.check().map_err(xlarge_platform::AppError::from)?;
    for available in [false, true] {
        if available {
            demo_on(&handle).await?;
        }
        let data = json!({"credits":(read.handler)(ctx.clone(),json!({})).await?});
        let choices = data
            .pointer(
                field("provider").properties["options_at"]
                    .as_str()
                    .expect("text value"),
            )
            .expect("text value")
            .as_array()
            .expect("text value");
        assert_eq!(choices.len(), usize::from(available));
        if available {
            assert_eq!(choices[0], "demo");
            let input =
                json!({"credits":data["credits"]["amounts"][0].to_string(),"provider":choices[0]});
            assert_eq!(
                serde_json::from_value::<Buy>(input)
                    .expect("selected package")
                    .credits,
                100
            );
        }
        let path = field("buy").properties["when"]
            .as_str()
            .expect("text value");
        assert_eq!(
            field("credits").properties["options_at"].as_str(),
            Some(path)
        );
        assert_eq!(
            data.pointer(path).expect("text value"),
            &if available {
                json!([100, 500, 1000])
            } else {
                json!([])
            }
        );
    }
    Ok(())
}

#[test]
fn a_package_is_paid_once_and_the_wallet_is_filled_once() -> Result<()> {
    // Demo collects at once and reads the process-wide answer queue.
    let _hold = crate::pay::hold_demo_script();
    xlarge_module_payment::engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(package_paid_once());
    xlarge_module_payment::engine::clear_script();
    ran
}

async fn package_paid_once() -> Result<()> {
    let (handle, ctx) = ready().await?;
    demo_on(&handle).await?;
    let bought = credits::buy(
        &ctx,
        Buy {
            credits: 100,
            provider: "demo".into(),
        },
    )
    .await?;
    assert_eq!(bought.state, "done");
    assert_eq!(bought.purchase.state, "paid");
    assert_eq!(
        xlarge_module_partners::credits::wallet(&handle).await?.left,
        100
    );
    // The package is fixed; a second action on the same purchase adds nothing.
    xlarge_module_partners::credits::settle_purchase(&handle, &bought.purchase.id).await?;
    assert_eq!(
        xlarge_module_partners::credits::wallet(&handle).await?.left,
        100
    );
    let shown = credits::shown(&ctx).await?;
    assert_eq!(shown.left, 100);
    assert_eq!(shown.purchases.len(), 1);
    assert!(!shown.entries.is_empty());
    let refund = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == "payment.refund")
        .expect("registered action");
    let inspect = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == "payment.refundable")
        .expect("review");
    let unused =
        (inspect.handler)(ctx.clone(), serde_json::json!({"id":bought.transaction})).await?;
    assert_eq!(unused["defaultChoice"], "automatic");
    assert_eq!(unused["choices"][0], "automatic");
    let part = (refund.handler)(
        ctx.clone(),
        serde_json::json!({"id":bought.transaction,"amountKurus":1}),
    )
    .await?;
    assert_eq!(part["takenBack"], false);
    assert_eq!(credits::shown(&ctx).await?.left, 100);
    // A refusal in the wallet rolls back the payment too.
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE refuse_debit ON TABLE credit_entry
        WHEN $event = 'CREATE' AND $after.kind = 'refund' THEN { THROW 'test refusal' }",
        )
        .await?
        .check()?;
    let balance = bought.purchase.amount_kurus - 1;
    assert!(
        xlarge_module_payment::engine::refund(&ctx, &bought.transaction, balance)
            .await
            .is_err()
    );
    assert_eq!(credits::shown(&ctx).await?.left, 100);
    assert_eq!(
        xlarge_module_payment::engine::opened(&ctx, &bought.transaction)
            .await?
            .refunded_kurus,
        1
    );
    handle
        .conn()
        .query("REMOVE EVENT refuse_debit ON TABLE credit_entry")
        .await?
        .check()?;
    let rest = (refund.handler)(
        ctx.clone(),
        serde_json::json!({"id":bought.transaction,"amountKurus":bought.purchase.amount_kurus-1}),
    )
    .await?;
    assert_eq!(rest["takenBack"], true);
    assert_eq!(credits::shown(&ctx).await?.left, 0);
    let second = credits::buy(
        &ctx,
        Buy {
            credits: 100,
            provider: "demo".into(),
        },
    )
    .await?;
    assert_ne!(second.transaction, bought.transaction);
    assert_eq!(credits::shown(&ctx).await?.left, 100);
    xlarge_module_partners::credits::spend(&handle, "sms", 12, None).await?;
    let inspect = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == "payment.refundable")
        .expect("registered action");
    let preview =
        (inspect.handler)(ctx.clone(), serde_json::json!({"id":second.transaction})).await?;
    assert_eq!(preview["usage"], "spent");
    assert_eq!(
        preview["remaining"],
        format!(
            "{}.{:02}",
            second.purchase.amount_kurus / 100,
            second.purchase.amount_kurus % 100
        )
    );
    let answer = (refund.handler)(
        ctx.clone(),
        serde_json::json!({"id":second.transaction,"amount":"15,00","choice":"keep","seenUsage":"spent"}),
    ).await?;
    assert_eq!(answer["refundedKurus"], 1500);
    (refund.handler)(
        ctx.clone(),
        serde_json::json!({"id":second.transaction,"amountKurus":100,"takeBack":true}),
    )
    .await?;
    assert_eq!(credits::shown(&ctx).await?.left, 0);
    (refund.handler)(
        ctx.clone(),
        serde_json::json!({"id":second.transaction,"amountKurus":second.purchase.amount_kurus-1600}),
    )
    .await?;
    assert_eq!(credits::shown(&ctx).await?.left, 0);
    Ok(())
}

#[tokio::test]
async fn a_package_nobody_names_is_refused() -> Result<()> {
    let (handle, ctx) = ready().await?;
    demo_on(&handle).await?;
    assert_eq!(
        credits::buy(
            &ctx,
            Buy {
                credits: 7,
                provider: "demo".into(),
            },
        )
        .await
        .expect_err("no package")
        .code,
        "payment.credit_package"
    );
    assert_eq!(
        xlarge_module_partners::credits::wallet(&handle).await?.left,
        0
    );
    Ok(())
}

#[tokio::test]
async fn credits_decline_a_provider_without_a_page_before_purchase() -> Result<()> {
    let (handle, ctx) = ready().await?;
    handle
        .conn()
        .query("CREATE payment_provider:iyzico SET kind='iyzico',enabled=true,live=false")
        .await?
        .check()?;
    let result = credits::buy(
        &ctx,
        Buy {
            credits: xlarge_module_partners::published::PACKAGES[0].credits,
            provider: "iyzico".into(),
        },
    )
    .await;
    assert!(result.is_err());
    assert!(credits::shown(&ctx).await?.purchases.is_empty());
    Ok(())
}
