//! A receipt read by the workspace's model (spec 113, decision 5): its
//! picture sent to the model the owner registered (spec 033), and what the
//! model found — the day, what was paid and its VAT — written as a new line
//! of a draft, marked as read, for the person to check. No model of the
//! workspace's own, no button, and no picture sent: the company's model is
//! blind and is never given the photograph (spec 148).
//!
//! The model's answer is never trusted beyond its shape: a day that is not a
//! day is today, a per cent the workspace has no purchase rate at is no VAT,
//! and an amount that is not a positive number is a receipt left unread.

use rust_decimal::Decimal;
use xlarge_platform::agents::provider::Provider;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::categories;
use crate::claims::{self, Writing};
use crate::model::{Claim, Reading};

/// What the model is told. Its answer is one JSON object and nothing else.
pub const READING: &str = "You read a photographed shop receipt or invoice. Answer with one JSON \
object and nothing else: {\"day\": the date on it as YYYY-MM-DD, \"gross\": the total paid, VAT \
included, as a number with a point and no currency, \"vatRate\": the VAT per cent it shows, as a \
number}. Where the receipt does not show one of them, give null for it. Never guess an amount.";

const ASK: &str = "Read this receipt.";

/// What the model said, read out of its words.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub day: Option<String>,
    pub gross: Option<Decimal>,
    pub rate: Option<Decimal>,
}

fn a_number(value: Option<&serde_json::Value>) -> Option<Decimal> {
    match value? {
        serde_json::Value::String(text) => {
            Decimal::from_str_exact(text.trim().replace(',', ".").as_str()).ok()
        }
        serde_json::Value::Number(number) => Decimal::from_str_exact(&number.to_string()).ok(),
        _ => None,
    }
}

/// The object in a model's words, fenced or not.
pub fn found_in(words: &str) -> Found {
    let (Some(from), Some(to)) = (words.find('{'), words.rfind('}')) else {
        return Found::default();
    };
    let Ok(said) = serde_json::from_str::<serde_json::Value>(&words[from..=to]) else {
        return Found::default();
    };
    Found {
        day: said["day"]
            .as_str()
            .map(str::trim)
            .filter(|day| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok())
            .map(str::to_string),
        gross: a_number(said.get("gross")).filter(|gross| *gross > Decimal::ZERO),
        rate: a_number(said.get("vatRate")).filter(|rate| *rate >= Decimal::ZERO),
    }
}

/// A receipt's picture read into a new line of a draft, with this provider:
/// what the action does with the workspace's own, and a test with a script.
pub async fn read_with(ctx: &Ctx, provider: &dyn Provider, reading: Reading) -> Result<Claim> {
    let handle = ctx.handle();
    let was = claims::row(handle, &reading.id).await?;
    if was.person != ctx.actor() && !claims::is_admin(ctx) {
        return Err(AppError::forbidden("expense.not_yours"));
    }
    if was.state != "draft" {
        return Err(AppError::new("expense.not_a_draft").on_field("state"));
    }
    let (file, bytes) = xlarge_platform::files::read(handle, ctx.files(), reading.file.trim())
        .await
        .map_err(|_| AppError::not_found("expense.no_such_file").on_field("file"))?;
    if !xlarge_platform::agents::PICTURES.contains(&file.content_type.as_str()) {
        return Err(AppError::new("expense.receipt_not_a_picture").on_field("file"));
    }
    let words =
        xlarge_platform::agents::look_at(provider, READING, ASK, &file.content_type, &bytes)
            .await?;
    let found = found_in(&words);
    let gross = found
        .gross
        .ok_or_else(|| AppError::new("expense.receipt_unread").on_field("file"))?;
    let rate = match found.rate {
        Some(rate) if rate > Decimal::ZERO => {
            xlarge_module_tax::published::for_purchase_at(handle, rate)
                .await?
                .map(|rate| (rate.code, rate.rate))
        }
        _ => None,
    };
    let category = match categories::named(handle, categories::READ_INTO).await {
        Ok(category) => category,
        Err(_) => categories::all(handle)
            .await?
            .into_iter()
            .find(|category| !category.archived)
            .map(|category| category.id)
            .ok_or_else(|| AppError::new("expense.no_categories").on_field("category"))?,
    };
    claims::write_line(
        ctx,
        Writing {
            claim: was.id.clone(),
            currency: was.currency.clone(),
            day: found
                .day
                .unwrap_or_else(|| ctx.today().date.format("%Y-%m-%d").to_string()),
            category,
            gross,
            rate,
            note: None,
            file: Some((file.id, file.name)),
            read: true,
        },
    )
    .await?;
    claims::claim(ctx, &was.id).await
}

/// The same, with the workspace's own model. The company's model is refused
/// before a picture is encoded: a receipt shows merchant, amounts and often a
/// card, and blind mode never sends a workspace value (spec 148).
pub async fn read(ctx: &Ctx, reading: Reading) -> Result<Claim> {
    if xlarge_platform::agents::model(ctx.handle())
        .await?
        .is_none()
    {
        return Err(AppError::new("expense.receipt_own_model").on_field("file"));
    }
    let provider = xlarge_platform::agents::provider_for(ctx.handle()).await?;
    read_with(ctx, provider.as_ref(), reading).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_answer_is_read_for_its_shape_and_nothing_more() {
        let found = found_in(
            "```json\n{\"day\": \"2026-10-03\", \"gross\": \"1.250,50\", \"vatRate\": 20}\n```",
        );
        assert_eq!(found.day.as_deref(), Some("2026-10-03"));
        assert_eq!(found.rate, Some(Decimal::from(20)));
        // A thousands mark is not read as a point.
        assert_eq!(found.gross, None);
        let found = found_in("{\"day\": \"3 October\", \"gross\": 240.5, \"vatRate\": null}");
        assert_eq!(found.day, None);
        assert_eq!(found.gross, Some(Decimal::new(2405, 1)));
        assert_eq!(found.rate, None);
        assert_eq!(found_in("I could not read it."), Found::default());
        assert_eq!(found_in("{\"gross\": -5}").gross, None);
    }
}
