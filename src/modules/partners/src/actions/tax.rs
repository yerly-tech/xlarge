//! Tax numbers a partner may carry, and the number an update leaves behind.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use super::records::get;
use crate::depth;
use crate::model::PartnerEdit;

/// A tax number for the partner's country. No country, and Turkey (TR), keep the
/// check digits. Another country keeps the shape in `tax::foreign_tax_id`.
pub fn tax_number_for(country: Option<&str>, text: Option<String>) -> Result<Option<String>> {
    match country.map(|code| code.to_ascii_uppercase()).as_deref() {
        None | Some("TR") => tax_number_checked(text),
        Some(country) => crate::tax::foreign_tax_id(country, text),
    }
}

/// A tax number as the tax authority writes it, or the refusal that says it is
/// not one (spec 020): ten digits for a company (VKN), eleven for a person
/// (TCKN), each with its check digits right. Spaces are taken out; an empty
/// box is no number.
pub fn tax_number_checked(text: Option<String>) -> Result<Option<String>> {
    let Some(text) = tidy(text) else {
        return Ok(None);
    };
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let refused = || AppError::new("partners.not_a_tax_number").on_field("taxNumber");
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(refused());
    }
    let d: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    let right = match d.len() {
        // VKN: each of the first nine digits shifted by its place, doubled up
        // by its place modulo nine; the last digit makes the sum end in nought.
        10 => {
            let mut sum = 0;
            for (i, digit) in d.iter().take(9).enumerate() {
                let shifted = (digit + 9 - i as u32) % 10;
                let mut weighted = (shifted * 2u32.pow(9 - i as u32)) % 9;
                if shifted != 0 && weighted == 0 {
                    weighted = 9;
                }
                sum += weighted;
            }
            (10 - sum % 10) % 10 == d[9]
        }
        // TCKN: never begins with nought; the tenth digit from the odd and
        // even places, the eleventh from the first ten.
        11 => {
            let odd: u32 = [0, 2, 4, 6, 8].iter().map(|&i| d[i]).sum();
            let even: u32 = [1, 3, 5, 7].iter().map(|&i| d[i]).sum();
            let tenth = (odd * 7 + 100 - even) % 10;
            let eleventh = d.iter().take(10).sum::<u32>() % 10;
            d[0] != 0 && tenth == d[9] && eleventh == d[10]
        }
        _ => false,
    };
    if right {
        Ok(Some(digits))
    } else {
        Err(refused())
    }
}
/// The tax number an update leaves behind, when the country or the number
/// moved. `None` means the column stays as it is.
pub(super) async fn tax_after(
    handle: &Handle,
    id: &str,
    edit: &PartnerEdit,
) -> Result<Option<Option<String>>> {
    if edit.tax_number.is_none() && edit.country.is_none() {
        return Ok(None);
    }
    let current = get(handle, id).await?;
    let country = match edit.country.clone() {
        Some(next) => depth::country_of(next)?,
        None => current.country.clone(),
    };
    let number = match edit.tax_number.clone() {
        Some(next) => next,
        None => current.tax_number.clone(),
    };
    let checked = tax_number_for(country.as_deref(), number)?;
    if edit.tax_number.is_some() || checked != current.tax_number {
        Ok(Some(checked))
    } else {
        Ok(None)
    }
}
