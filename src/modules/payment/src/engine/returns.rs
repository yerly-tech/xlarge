//! A selling module supplies a computed usage field on the transaction.
//! It describes use of the purchase, or NONE for money-only refunds.
//! The same expression is read again inside the guarded write.
use crate::hooks::{CREDIT_USAGE, REFUND_MAIL, REFUND_USAGE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{READ_IN, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::outgoing::{self, Outgoing};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Choice {
    Automatic,
    Keep,
    Take,
}

#[derive(Default)]
pub(super) struct Decision {
    pub take: bool,
    pub seen: Option<String>,
    pub version: Option<i64>,
    pub provider: bool,
    pub record_panel: bool,
    pub legacy: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    id: String,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    amount_kurus: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_decimal")]
    amount: Option<Option<rust_decimal::Decimal>>,
    take_back: Option<bool>,
    choice: Option<Choice>,
    seen_usage: Option<String>,
    version: Option<i64>,
    #[serde(default)]
    decision_only: bool,
    #[serde(default)]
    record_panel: bool,
}

pub(crate) async fn submit(ctx: &Ctx, input: Value) -> Result<Value> {
    let a: Asked = serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
    let take = a
        .take_back
        .or_else(|| a.choice.map(|c| matches!(c, Choice::Take)));
    let invalid = || AppError::new("payment.refund_state").on_field("amount");
    let decision = Decision {
        take: take.unwrap_or(false),
        seen: a.seen_usage,
        record_panel: a.record_panel,
        version: a.version,
        ..Default::default()
    };
    let paid = if a.decision_only {
        if a.amount.flatten().is_some()
            || a.amount_kurus.is_some()
            || take.is_none()
            || decision.seen.is_none()
            || decision.version.is_none()
        {
            return Err(invalid());
        }
        decide(ctx, &a.id, &decision).await?
    } else {
        let minor = match (a.amount.flatten(), a.amount_kurus) {
            (None, Some(n)) => n,
            (Some(amount), None) => {
                let payment = super::load(ctx.handle(), &a.id).await?;
                let places = crate::published::places_of(ctx.handle(), &payment.currency).await?;
                super::minor_of(amount, i64::from(places))?
            }
            _ => return Err(invalid()),
        };
        super::refund_with(ctx, &a.id, minor, decision).await?
    };
    serde_json::to_value(paid).map_err(|_| AppError::internal("action.bad_output"))
}

/// Settle the purchase only. The provider has already returned the money.
async fn decide(ctx: &Ctx, id: &str, d: &Decision) -> Result<super::Attempt> {
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    let (open, companies) = bound(ctx.handle());
    let write = ctx.handle().guarded(format!(
        "LET $usage = (SELECT VALUE ({REFUND_USAGE} ?? ({CREDIT_USAGE})) FROM ONLY type::record('payment_transaction', $id) WHERE {READ_IN});
         IF $usage = NONE OR $usage != $seen {{ THROW '{{\"code\":\"payment.refund.changed\"}}' }};
         LET $decided = (UPDATE type::record('payment_transaction',$id) SET
             taken_back = $take, refund_pending = false, version += 1
             WHERE {READ_IN} AND refund_pending = true AND version = $version
             AND taken_back != true AND refunded_kurus > 0 RETURN VALUE id);
         IF array::len($decided) != 1 {{ THROW '{{\"code\":\"payment.stale\"}}' }};"
    ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", id.to_owned())
        .bind("seen", d.seen.clone())
        .bind("take", d.take)
        .bind("version", d.version);
    crate::hooks::return_purchase(write).run().await?;
    let paid = super::load(ctx.handle(), id).await?;
    if let Err(err) = notify(ctx, &paid).await {
        tracing::warn!(payment=%paid.id,code=%err.code,"refund decision mail could not be queued");
    }
    Ok(paid)
}

#[derive(Deserialize, Serialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct Review {
    id: String,
    document: String,
    currency: String,
    remaining: i64,
    usage: Option<String>,
    taken_back: bool,
    pending: bool,
    local: bool,
    panel: bool,
    refunded: i64,
    version: i64,
}

async fn show(ctx: &Ctx, row: Review) -> Result<Value> {
    let places = crate::published::places_of(ctx.handle(), &row.currency).await?;
    let display = |minor| -> Result<String> {
        let amount = super::decimal_of(minor, i64::from(places))?;
        let text = format!("{:.*}", places as usize, amount);
        Ok(if matches!(ctx.language(), "tr" | "de") {
            text.replace('.', ",")
        } else {
            text
        })
    };
    let local = row.local && row.remaining > 0;
    let automatic = local && row.usage.as_deref() == Some("unused");
    let first = if automatic { "automatic" } else { "keep" };
    let outcome = if row.pending {
        "pending"
    } else if row.taken_back {
        "taken"
    } else if row.refunded == 0 {
        "open"
    } else if row.usage.is_some() {
        "kept_status"
    } else {
        "recorded"
    };
    Ok(
        serde_json::json!({"id":row.id,"document":row.document,"currency":row.currency,
        "remaining":display(row.remaining)?,"refunded":display(row.refunded)?,"usage":row.usage,
        "takenBack":row.taken_back,"outcome":outcome,"version":row.version,
        "local":local,"panel":local && row.panel,"decisionOnly":row.pending,
        "choices":[first, "take"],"defaultChoice":first,"canSubmit":local||row.pending,
        "choice":!row.taken_back && row.usage.is_some()}),
    )
}

pub(crate) async fn preview(ctx: &Ctx, id: Option<&str>) -> Result<Value> {
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx.handle().company_read().conn().query(format!(
            "SELECT record::id(id) AS id, document_kind + ':' + document_id AS document,
                currency, amount_kurus - refunded_kurus AS remaining, refunded_kurus AS refunded, version,
                (refund_pending ?? false) AS pending, (provider IN ['demo','transfer','iyzico']) AS local, (provider = 'iyzico') AS panel,
                ({REFUND_USAGE} ?? ({CREDIT_USAGE})) AS usage, (taken_back ?? false) AS taken_back
         FROM payment_transaction WHERE {READ_IN} AND state IN ['done','partly_refunded','refunded']
            AND (provider IN ['demo','transfer','iyzico'] OR refunded_kurus > 0)
            AND ($target = NONE OR id = type::record('payment_transaction',$target))
         ORDER BY pending DESC, id DESC",
        ))
        .bind(("target", id.map(str::to_owned)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?;
    let mut rows: Vec<Review> = response.take(0)?;
    if id.is_some() {
        let row = rows
            .pop()
            .ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))?;
        show(ctx, row).await
    } else {
        let mut shown = Vec::with_capacity(rows.len());
        for row in rows {
            shown.push(show(ctx, row).await?);
        }
        Ok(Value::Array(shown))
    }
}

pub(super) async fn notify(ctx: &Ctx, paid: &super::Attempt) -> Result<()> {
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT ({REFUND_MAIL}) AS address, (refund_pending ?? false) AS pending
         FROM ONLY type::record('payment_transaction',$id) WHERE {READ_IN}",
        ))
        .bind(("id", paid.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?;
    #[derive(Deserialize, SurrealValue)]
    struct Recipient {
        address: Option<String>,
        pending: bool,
    }
    let Some(Recipient {
        address: Some(address),
        pending,
    }): Option<Recipient> = response.take(0)?
    else {
        return Ok(());
    };
    let word = |key| xlarge_platform::i18n::say_from(crate::dictionary, ctx.language(), key, &[]);
    outgoing::queue(
        ctx,
        Outgoing {
            kind: format!(
                "payment.refund.{}.{}",
                paid.refunded_kurus,
                if pending { "money" } else { "purchase" }
            ),
            about: format!("payment_transaction:{}", paid.id),
            address,
            subject: word("payment.refund.title"),
            body: word(
                crate::published::Refund {
                    taken: paid.taken_back,
                    partial: paid.state == "partly_refunded",
                    purchase: !pending,
                }
                .message(),
            ),
            files: vec![],
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    Ok(())
}
