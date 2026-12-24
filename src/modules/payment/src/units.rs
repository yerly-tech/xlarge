//! The unit each card provider counts an amount in.
//!
//! This product keeps an amount as whole minor units of its currency, at the
//! places ISO 4217 gives it: 1234 is 1,234 yen, 12.34 lira and 1.234 Kuwaiti
//! dinars. A provider's own document says which unit it takes, and the two are
//! not always one: Stripe and Adyen want an Icelandic króna times a hundred,
//! PayPal wants no decimals of a forint. Each table below is that document's,
//! read in December 2026.
//!
//! A currency the document does not name, and an amount finer than the
//! provider counts, is refused before anything is sent. A factor is never
//! assumed: a wrong one charges a card ten or a hundred times too much.
//!
//! - iyzico: `docs.iyzico.com`, "Create Non3D Payment": `price` is a decimal,
//!   `currency` one of six.
//! - Stripe: `docs.stripe.com/currencies`: two decimals unless said otherwise,
//!   none for the zero-decimal list, and the króna and the Ugandan shilling
//!   sent as if they had two. The page names no unit for a currency with three.
//! - PayPal: `developer.paypal.com/api/rest/reference/currency-codes`: three
//!   of its currencies "do not support decimals".
//! - Adyen: `docs.adyen.com/development-resources/currency-codes`: "the
//!   decimals in the table on this page are leading" where ISO 4217 differs.
//! - Mollie: `docs.mollie.com/docs/multicurrency`.
//! - PayTR: `dev.paytr.com`: a payment is the amount times a hundred, in one
//!   of five; a refund (`/en/iade-api`) is a decimal, `11.97`.
//! - Param: `dev.param.com.tr`, its foreign currency page: two decimals, in
//!   one of four.

use rust_decimal::Decimal;
use xlarge_platform::error::{AppError, Result};

const IYZICO: &str = "TRY USD EUR GBP NOK CHF";
const PAYTR: &str = "TRY USD EUR GBP RUB";
const PARAM: &str = "TRY USD EUR GBP";

const PAYPAL_TWO: &str = "AUD BRL CAD CHF CNY CZK DKK EUR GBP HKD ILS MXN MYR NOK NZD PHP PLN \
     RUB SEK SGD THB USD";
const PAYPAL_NONE: &str = "HUF JPY TWD";

const MOLLIE_TWO: &str = "AED AUD BRL CAD CHF CZK DKK EUR GBP HKD HUF ILS MXN MYR NOK NZD PHP PLN \
     RON RUB SEK SGD THB TWD UAH USD ZAR";
const MOLLIE_NONE: &str = "ISK JPY";

const STRIPE_NONE: &str = "BIF CLP DJF GNF JPY KMF KRW MGA PYG RWF VND VUV XAF XOF XPF";
/// No decimals any more, and still sent as if they had two.
const STRIPE_AS_TWO: &str = "ISK UGX";

const ADYEN_NONE: &str = "CVE DJF GNF IDR JPY KMF KRW PYG RWF UGX VND VUV XAF XOF XPF";
const ADYEN_THREE: &str = "BHD IQD JOD KWD LYD OMR TND";
const ADYEN_TWO: &str = "AED ALL AMD AOA ARS AUD AWG AZN BAM BBD BDT BMD BND BOB BRL BSD BWP BYN \
     BZD CAD CHF CLP CNH CNY COP CRC CUP CZK DKK DOP DZD EGP ETB EUR FJD FKP GBP GEL GHS GIP GMD \
     GTQ GYD HKD HNL HTG HUF ILS INR ISK JMD KES KGS KHR KYD KZT LAK LKR MAD MDL MKD MMK MNT MOP \
     MRU MUR MVR MWK MXN MYR MZN NAD NGN NIO NOK NPR NZD PAB PEN PGK PHP PKR PLN QAR RON RSD RUB \
     SAR SBD SCR SEK SGD SHP SLE SOS SRD STN SVC SZL THB TOP TRY TTD TWD TZS UAH USD UYU UZS VEF \
     WST XCD XCG YER ZAR ZMW";

fn names(list: &str, currency: &str) -> bool {
    list.split_whitespace().any(|code| code == currency)
}

/// How many places a provider counts a currency at, by its own document.
/// `None` where the document does not say. `ours` is what ISO 4217 says.
fn places_at(provider: &str, currency: &str, ours: u32) -> Option<u32> {
    let of = |tables: &[(&str, u32)]| {
        tables
            .iter()
            .find(|(list, _)| names(list, currency))
            .map(|(_, places)| *places)
    };
    match provider {
        "iyzico" => of(&[(IYZICO, 2)]),
        "paytr" => of(&[(PAYTR, 2)]),
        "param" => of(&[(PARAM, 2)]),
        "paypal" => of(&[(PAYPAL_TWO, 2), (PAYPAL_NONE, 0)]),
        "mollie" => of(&[(MOLLIE_TWO, 2), (MOLLIE_NONE, 0)]),
        "adyen" => of(&[(ADYEN_TWO, 2), (ADYEN_NONE, 0), (ADYEN_THREE, 3)]),
        // Its rule for a currency it does not name is two decimals. That is
        // only safe to follow where the currency has two.
        "stripe" => of(&[(STRIPE_NONE, 0), (STRIPE_AS_TWO, 2)]).or((ours == 2).then_some(2)),
        _ => None,
    }
}

/// Refused by name unless the provider's document names the currency, which
/// has `places`.
pub(crate) fn taken(provider: &str, currency: &str, places: u32) -> Result<()> {
    places_at(provider, currency, places)
        .map(|_| ())
        .ok_or_else(|| not_taken(provider, currency))
}

pub(crate) fn not_taken(provider: &str, currency: &str) -> AppError {
    AppError::new("payment.provider_currency")
        .with("provider", provider)
        .with("currency", currency)
        .on_field("currency")
}

/// Whole units at `from` places as whole units at `to`: `None` when some of
/// it would be lost.
fn rescaled(units: i64, from: u32, to: u32) -> Option<i64> {
    if to >= from {
        return units.checked_mul(10_i64.checked_pow(to - from)?);
    }
    let factor = 10_i64.checked_pow(from - to)?;
    (units % factor == 0).then_some(units / factor)
}

/// An amount as one provider counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counted {
    /// Whole units, for a provider that takes a whole number.
    pub units: i64,
    places: u32,
}

impl Counted {
    /// The same as decimal words, for a provider that takes those: `"12.34"`,
    /// `"1234"`, `"1.234"`. Never a float.
    pub fn words(self) -> String {
        Decimal::new(self.units, self.places).to_string()
    }
}

/// `minor` whole minor units of `currency`, which has `places`, as `provider`
/// counts them. Refused by name where the provider does not take the currency
/// or cannot carry the whole amount.
pub(crate) fn sent(provider: &str, minor: i64, currency: &str, places: u32) -> Result<Counted> {
    let currency = currency.trim().to_ascii_uppercase();
    let theirs =
        places_at(provider, &currency, places).ok_or_else(|| not_taken(provider, &currency))?;
    let units = rescaled(minor, places, theirs).ok_or_else(|| {
        AppError::new("payment.provider_amount")
            .with("provider", provider)
            .with("currency", currency)
            .on_field("amountKurus")
    })?;
    Ok(Counted {
        units,
        places: theirs,
    })
}

/// The way back: `units` as `provider` counts them, as whole minor units of
/// `currency`, which has `places`.
pub(crate) fn read(provider: &str, units: i64, currency: &str, places: u32) -> Result<i64> {
    let currency = currency.trim().to_ascii_uppercase();
    let theirs =
        places_at(provider, &currency, places).ok_or_else(|| not_taken(provider, &currency))?;
    rescaled(units, theirs, places).ok_or_else(|| AppError::new("payment.provider_bad_answer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each document says of 1234 minor units: yen, dinars, lira, and
    /// the currencies where a provider and ISO 4217 differ.
    #[test]
    fn each_provider_is_sent_the_unit_its_own_document_names() {
        for (provider, currency, places, minor, words) in [
            ("iyzico", "TRY", 2, 1234, Some("12.34")),
            ("iyzico", "JPY", 0, 1234, None),
            ("iyzico", "KWD", 3, 1234, None),
            ("stripe", "TRY", 2, 1234, Some("12.34")),
            ("stripe", "JPY", 0, 1234, Some("1234")),
            ("stripe", "KWD", 3, 1234, None),
            ("stripe", "ISK", 0, 5, Some("5.00")),
            ("stripe", "UGX", 0, 5, Some("5.00")),
            ("paypal", "EUR", 2, 1234, Some("12.34")),
            ("paypal", "JPY", 0, 1234, Some("1234")),
            ("paypal", "HUF", 2, 1200, Some("12")),
            ("paypal", "KWD", 3, 1234, None),
            ("paypal", "TRY", 2, 1234, None),
            ("mollie", "JPY", 0, 1234, Some("1234")),
            ("mollie", "EUR", 2, 1234, Some("12.34")),
            ("mollie", "KWD", 3, 1234, None),
            ("mollie", "TRY", 2, 1234, None),
            ("adyen", "TRY", 2, 1234, Some("12.34")),
            ("adyen", "JPY", 0, 1234, Some("1234")),
            ("adyen", "KWD", 3, 1234, Some("1.234")),
            ("adyen", "ISK", 0, 5, Some("5.00")),
            ("adyen", "IDR", 2, 1200, Some("12")),
            ("paytr", "TRY", 2, 1234, Some("12.34")),
            ("paytr", "JPY", 0, 1234, None),
            ("param", "TRY", 2, 1234, Some("12.34")),
            ("param", "KWD", 3, 1234, None),
        ] {
            let found = sent(provider, minor, currency, places);
            match words {
                Some(words) => {
                    let found = found.expect("a currency it takes");
                    assert_eq!(found.words(), words, "{provider} {currency}");
                    assert_eq!(
                        read(provider, found.units, currency, places).expect("the way back"),
                        minor,
                        "{provider} {currency}"
                    );
                }
                None => {
                    let why = found.expect_err("a currency it does not take");
                    assert_eq!(why.code, "payment.provider_currency");
                    assert_eq!(
                        why.params.get("provider").map(String::as_str),
                        Some(provider)
                    );
                    assert_eq!(
                        why.params.get("currency").map(String::as_str),
                        Some(currency)
                    );
                }
            }
        }
    }

    /// PayPal takes whole forints. A part of one is refused, never dropped,
    /// and so is an amount the sum would not fit.
    #[test]
    fn an_amount_a_provider_cannot_carry_whole_is_refused() {
        let why = sent("paypal", 1234, "HUF", 2).expect_err("a part of a forint");
        assert_eq!(why.code, "payment.provider_amount");
        let why = sent("stripe", i64::MAX, "ISK", 0).expect_err("too much");
        assert_eq!(why.code, "payment.provider_amount");
        let why = read("adyen", 1, "ISK", 0).expect_err("a part of a krona");
        assert_eq!(why.code, "payment.provider_bad_answer");
    }

    /// A code in two tables of one provider would be answered by the first.
    #[test]
    fn no_provider_names_a_currency_twice() {
        for tables in [
            vec![IYZICO],
            vec![PAYTR],
            vec![PARAM],
            vec![PAYPAL_TWO, PAYPAL_NONE],
            vec![MOLLIE_TWO, MOLLIE_NONE],
            vec![STRIPE_NONE, STRIPE_AS_TWO],
            vec![ADYEN_TWO, ADYEN_NONE, ADYEN_THREE],
        ] {
            let mut codes: Vec<&str> = tables
                .iter()
                .flat_map(|list| list.split_whitespace())
                .collect();
            let all = codes.len();
            assert!(codes.iter().all(|code| code.len() == 3), "{codes:?}");
            codes.sort_unstable();
            codes.dedup();
            assert_eq!(codes.len(), all);
        }
    }
}
