//! The EPC QR on a euro invoice (spec 178, A45).
//!
//! The text is the SEPA credit-transfer payload of EPC069-12, version 002:
//! the service tag, an empty BIC (a transfer inside SEPA no longer needs
//! one), the seller's name, the IBAN, the amount still open and the invoice
//! number. A test reads that text back. The PDF draws it as a QR; the test
//! does not read the picture.
//!
//! A TR invoice's EMV payload is [`crate::emv::payload`]. It is merchant
//! presented, country TR and currency 949, from the fields the caller passes.
//! This file stays the euro credit-transfer text.
//!
//! Invoice owns the question (ADR 0050). The crate that keeps the accounts
//! answers with the one live euro account of the invoice's own company (spec
//! 189). Two accounts, or none, is no answer: the page does not guess which
//! one to print, and never prints another company's account.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Invoice;

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored: the host sets it, nobody else appends.
static PORT: OnceLock<&'static dyn EuroAccount> = OnceLock::new();

/// What the host supplies: the IBAN of the one live euro account of
/// `company`, or nothing when that company has not exactly one. Another
/// company's account is never the answer, even for a person who reads both.
///
/// The future is boxed so the host can hold one implementation. An action
/// handler is a function pointer and cannot carry the value itself.
pub trait EuroAccount: Send + Sync {
    fn euro_iban<'a>(
        &'a self,
        handle: &'a Handle,
        company: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>>;
}

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn EuroAccount) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer. A product that mounts invoice
/// without the accounts has not, and no invoice prints a code.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// The wired answer for `company`, or nothing when the host wired none.
pub async fn ask(ctx: &Ctx, company: &str) -> Result<Option<String>> {
    match PORT.get().copied() {
        Some(port) if ctx.workspace_keeps_records("bank").await? => {
            port.euro_iban(ctx.handle(), company).await
        }
        _ => Ok(None),
    }
}

/// The payload a euro invoice prints, or nothing when it should not.
///
/// Nothing when the currency is not euro, nothing is still open, the seller
/// has no name, or the invoice's company has no single euro IBAN. The amount is the open
/// balance in whole minor units, half up at the currency's places.
pub async fn for_invoice(ctx: &Ctx, invoice: &Invoice) -> Result<Option<String>> {
    let handle = ctx.handle();
    if invoice.row.currency != "EUR"
        || invoice.row.kind == "return"
        || invoice.open <= Decimal::ZERO
    {
        return Ok(None);
    }
    let Some(places) = u32::try_from(invoice.row.places)
        .ok()
        .filter(|places| *places <= 8)
    else {
        return Ok(None);
    };
    let company = crate::invoices::company_of(handle, &invoice.row.id).await?;
    let Some(iban) = ask(ctx, &company).await? else {
        return Ok(None);
    };
    let seller = crate::identity::get(handle).await?;
    let Some(name) = seller.legal_name.filter(|name| !name.trim().is_empty()) else {
        return Ok(None);
    };
    let minor = minor_units(invoice.open, places)?;
    let number = invoice.row.number.as_deref().unwrap_or("");
    Ok(payload(
        &invoice.row.currency,
        &name,
        &iban,
        minor,
        places,
        number,
    ))
}

/// The EPC text, or nothing when this is not a euro amount that can be paid.
pub fn payload(
    currency: &str,
    name: &str,
    iban: &str,
    minor: i64,
    places: u32,
    number: &str,
) -> Option<String> {
    if currency != "EUR" || minor <= 0 {
        return None;
    }
    let name = beneficiary(name)?;
    let iban = iban_shape(iban)?;
    let amount = amount_text(minor, places);
    let reference = reference_of(number);
    Some(
        [
            "BCD",
            "002",
            "1",
            "SCT",
            "",
            name.as_str(),
            iban.as_str(),
            amount.as_str(),
            "",
            "",
            reference.as_str(),
        ]
        .join("\n"),
    )
}

/// The fields a scanner's text carries, read back from the payload.
///
/// This is the text, not the picture. A line out of place is nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub name: String,
    pub iban: String,
    pub amount: String,
    pub remittance: String,
}

/// Read the payload back. Nothing when it is not an EPC credit transfer.
pub fn decode(text: &str) -> Option<Decoded> {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.first().copied() != Some("BCD")
        || lines.get(1).copied() != Some("002")
        || lines.get(2).copied() != Some("1")
        || lines.get(3).copied() != Some("SCT")
        || lines.len() < 8
    {
        return None;
    }
    Some(Decoded {
        name: (*lines.get(5)?).to_string(),
        iban: (*lines.get(6)?).to_string(),
        amount: (*lines.get(7)?).to_string(),
        remittance: lines.get(10).copied().unwrap_or("").to_string(),
    })
}

/// Whole minor units, half up at `places`. An amount that does not fit in a
/// whole number of them is refused rather than truncated.
fn minor_units(amount: Decimal, places: u32) -> Result<i64> {
    let rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    let factor = Decimal::from(
        10i64
            .checked_pow(places)
            .ok_or_else(|| AppError::new("formula.overflow"))?,
    );
    let minor = rounded
        .checked_mul(factor)
        .ok_or_else(|| AppError::new("formula.overflow"))?;
    if !minor.fract().is_zero() {
        return Err(AppError::new("formula.overflow"));
    }
    minor
        .to_i64()
        .ok_or_else(|| AppError::new("formula.overflow"))
}

/// The name a transfer shows: one line, at most seventy characters.
fn beneficiary(name: &str) -> Option<String> {
    let cleaned = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = cleaned.chars().take(70).collect();
    if clipped.is_empty() {
        None
    } else {
        Some(clipped)
    }
}

/// An IBAN's shape, without spaces and in capitals. The check digits were
/// already proved where the account was typed; a shape that is not an IBAN
/// is not printed.
fn iban_shape(typed: &str) -> Option<String> {
    let iban: String = typed
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let shaped = (15..=34).contains(&iban.len())
        && iban
            .as_bytes()
            .get(..2)
            .is_some_and(|bytes| bytes.iter().all(|byte| byte.is_ascii_alphabetic()))
        && iban
            .as_bytes()
            .get(2..4)
            .is_some_and(|bytes| bytes.iter().all(|byte| byte.is_ascii_digit()))
        && iban
            .as_bytes()
            .get(4..)
            .is_some_and(|bytes| bytes.iter().all(|byte| byte.is_ascii_alphanumeric()));
    shaped.then_some(iban)
}

/// `EUR` and the amount, at most twelve characters, or empty when it does
/// not fit. An empty amount is what the guideline allows; a truncated one
/// would ask for the wrong money.
fn amount_text(minor: i64, places: u32) -> String {
    if minor <= 0 || places > 8 {
        return String::new();
    }
    let scale = 10i64.saturating_pow(places);
    if scale == 0 {
        return String::new();
    }
    let major = minor / scale;
    let frac = (minor % scale).abs();
    let mut text = String::from("EUR");
    text.push_str(&major.to_string());
    if places > 0 {
        text.push('.');
        // One hole, nothing else: a format string with two holes is read as
        // a query this scan cannot check (platform module-boundary R2).
        let digits = places as usize;
        text.push_str(&format!("{frac:0digits$}"));
    }
    if text.len() <= 12 {
        text
    } else {
        String::new()
    }
}

/// The invoice number, one line, at most one hundred and forty characters.
fn reference_of(number: &str) -> String {
    let cleaned: String = number
        .chars()
        .filter(|c| *c != '\n' && *c != '\r')
        .collect();
    cleaned.trim().chars().take(140).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const IBAN: &str = "DE89370400440532013000";

    #[test]
    fn a_euro_amount_decodes_to_the_name_the_iban_and_the_number() {
        let text =
            payload("EUR", "Acme Lab", IBAN, 12_000, 2, "EAR2026000000001").expect("a payload");
        let read = decode(&text).expect("the text");
        assert_eq!(read.name, "Acme Lab");
        assert_eq!(read.iban, IBAN);
        assert_eq!(read.amount, "EUR120.00");
        assert_eq!(read.remittance, "EAR2026000000001");
        assert!(text.starts_with("BCD\n002\n1\nSCT\n\n"));
    }

    // turkish-on-purpose: a seller name in Turkish letters must reach the
    // EPC text whole; the dotted and dotless letters are what is measured.
    #[test]
    fn a_name_keeps_its_letters_and_loses_the_line_break() {
        let text = payload("EUR", "Ölçüm\nLaboratuvarı", IBAN, 1, 2, "N-1").expect("a payload");
        let read = decode(&text).expect("the text");
        assert_eq!(read.name, "Ölçüm Laboratuvarı");
        assert_eq!(read.amount, "EUR0.01");
    }

    #[test]
    fn a_long_name_stops_at_seventy_characters_and_a_wide_amount_is_left_blank() {
        let name = "A".repeat(80);
        let text = payload(
            "EUR",
            &name,
            "de89 3704 0044 0532 0130 00",
            100_000_000,
            2,
            "N",
        )
        .expect("a payload");
        let read = decode(&text).expect("the text");
        assert_eq!(read.name.chars().count(), 70);
        assert_eq!(read.iban, IBAN);
        assert_eq!(read.amount, "");
        let fits = payload("EUR", "Acme", IBAN, 99_999_999, 2, "N").expect("fits");
        assert_eq!(decode(&fits).expect("the text").amount, "EUR999999.99");
    }

    #[test]
    fn anything_that_is_not_a_payable_euro_invoice_is_no_code() {
        assert!(payload("TRY", "Acme", IBAN, 100, 2, "N").is_none());
        assert!(payload("EUR", "Acme", IBAN, 0, 2, "N").is_none());
        assert!(payload("EUR", "Acme", IBAN, -1, 2, "N").is_none());
        assert!(payload("EUR", "  ", IBAN, 100, 2, "N").is_none());
        assert!(payload("EUR", "Acme", "not an iban", 100, 2, "N").is_none());
        assert!(decode("not a code").is_none());
    }
}
