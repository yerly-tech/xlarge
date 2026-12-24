use rust_decimal::Decimal;
use rust_decimal::prelude::RoundingStrategy;

use crate::model::{Invoice, Line};

pub(super) fn shares(invoice: &Invoice) -> Vec<(Decimal, Decimal, Decimal, Option<&str>)> {
    if !invoice.vat_by_rate.is_empty() {
        return invoice
            .vat_by_rate
            .iter()
            .map(|share| {
                let exemption = invoice
                    .lines
                    .iter()
                    .find(|line| line.row.vat_rate == share.rate)
                    .and_then(|line| line.row.exemption_code.as_deref());
                (share.rate, share.base, share.vat, exemption)
            })
            .collect();
    }
    let rate = invoice
        .lines
        .first()
        .map(|line| line.row.vat_rate)
        .unwrap_or(Decimal::ZERO);
    let exemption = invoice
        .lines
        .first()
        .and_then(|line| line.row.exemption_code.as_deref());
    vec![(rate, invoice.net, invoice.vat, exemption)]
}

/// A sale is 380, a return is 381. A down payment is still a commercial invoice.
pub(super) fn type_code(invoice: &Invoice) -> &'static str {
    if invoice.row.kind == "return" {
        "381"
    } else {
        "380"
    }
}

/// A stored Leitweg-ID, or the note, or the customer's tax number.
pub(super) fn buyer_reference(invoice: &Invoice, stored: Option<&str>) -> String {
    if let Some(stored) = stored.map(str::trim).filter(|stored| !stored.is_empty()) {
        return stored.to_string();
    }
    if let Some(note) = invoice
        .row
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
    {
        return note.to_string();
    }
    if let Some(tax) = invoice
        .row
        .customer_tax_number
        .as_deref()
        .map(str::trim)
        .filter(|tax| !tax.is_empty())
    {
        return tax.to_string();
    }
    invoice.row.number.clone().unwrap_or_default()
}

pub(super) fn price_of(line: &Line) -> Decimal {
    if line.row.discount.is_zero() || line.row.qty.is_zero() {
        line.row.unit_price
    } else {
        line.net / line.row.qty
    }
}

pub(super) fn category(rate: Decimal, exemption: Option<&str>) -> &'static str {
    if rate > Decimal::ZERO {
        "S"
    } else if exemption
        .map(str::trim)
        .is_some_and(|code| !code.is_empty())
    {
        "E"
    } else {
        "Z"
    }
}

pub(super) fn vat_id(tax_number: Option<&str>, country: &str) -> Option<String> {
    let number = tax_number
        .map(str::trim)
        .filter(|number| !number.is_empty())?;
    let country = country_code(country);
    if number.len() >= 2 && number.chars().take(2).all(|c| c.is_ascii_alphabetic()) {
        Some(number.to_string())
    } else {
        Some(format!("{country}{number}"))
    }
}

pub(super) fn country_code(country: &str) -> String {
    let code = country.trim();
    if code.is_empty() {
        "TR".into()
    } else {
        code.to_ascii_uppercase()
    }
}

pub(super) fn unit_code(unit: Option<&str>) -> &'static str {
    match unit.unwrap_or("").to_ascii_uppercase().as_str() {
        "KG" => "KGM",
        "G" => "GRM",
        "MG" => "MGM",
        "TON" | "T" => "TNE",
        "L" => "LTR",
        "ML" => "MLT",
        "M" => "MTR",
        "M2" => "MTK",
        "M3" => "MTQ",
        "H" | "HOUR" => "HUR",
        "DAY" => "DAY",
        _ => "C62",
    }
}

/// An amount: two decimal places in every currency, half away from zero. The
/// format fixes them: EN 16931's BR-DEC rules, "The allowed maximum number of
/// decimals for the Invoice line net amount (BT-131) is 2", and the same for
/// every total and VAT amount. A dinar's third place cannot be carried here.
/// A whole number is still written with two, so 100 is `100.00`.
pub(super) fn money(value: Decimal) -> String {
    written(value, 2)
}

/// A unit price (BT-146), at the currency's places and never fewer than two:
/// Peppol BIS Billing 3.0, "Unit price amount does not set restrictions on
/// number of decimals, as contrast to the Amount type."
pub(super) fn price(value: Decimal, places: i64) -> String {
    written(value, u32::try_from(places).unwrap_or(2).max(2))
}

fn written(value: Decimal, places: u32) -> String {
    let scaled = value.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    let negative = scaled.is_sign_negative();
    let plain = scaled.abs().to_string();
    let (whole, frac) = plain.split_once('.').unwrap_or((plain.as_str(), ""));
    let mut frac = frac.to_string();
    while frac.len() < places as usize {
        frac.push('0');
    }
    let body = format!("{whole}.{frac}");
    if negative { format!("-{body}") } else { body }
}

pub(super) fn compact_date(iso: &str) -> String {
    iso.chars().filter(|c| c.is_ascii_digit()).collect()
}

pub(super) fn text(value: &str) -> String {
    value.trim().to_string()
}

pub(super) fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dinar_s_price_keeps_its_third_place_and_an_amount_has_two() {
        let dinars = Decimal::new(1234, 3);
        assert_eq!(price(dinars, 3), "1.234");
        assert_eq!(price(dinars, 2), "1.23");
        assert_eq!(price(Decimal::from(65), 0), "65.00");
        assert_eq!(money(dinars), "1.23");
    }
}
