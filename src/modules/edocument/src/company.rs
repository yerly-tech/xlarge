//! Whose an e-document is (spec 189).
//!
//! A sent one is its invoice's company's. A received one is the company's it is
//! addressed to: the one whose tax number the file gives for the buyer.

use std::collections::BTreeMap;

use xlarge_platform::company::of_records;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::DEFAULT_COMPANY;

pub(crate) use xlarge_platform::company::{READ_AND, READ_IN, bound, write_company};

/// A line's draft is in a company of this request's.
pub(crate) const THROUGH_DRAFT: &str = "($xl_open = true OR \
     record::id(draft.company ?? type::record('company', 'the')) IN $xl_companies)";

/// A response message's document is in a company of this request's.
pub(crate) const THROUGH_DOCUMENT: &str = "($xl_open = true OR \
     record::id(document.company ?? type::record('company', 'the')) IN $xl_companies)";

/// A tax number, and the country it is of where its side says one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaxNumber {
    /// Capitals and digits, nothing between.
    number: String,
    country: Option<String>,
}

/// The country a number is of where nobody says one, as on a partner's screen.
const UNSAID: &str = "TR";

impl TaxNumber {
    pub(crate) fn new(number: &str, country: Option<&str>) -> Self {
        Self {
            number: plain(number),
            country: country
                .map(plain)
                .filter(|code| !code.is_empty())
                .map(|code| country_code(&code).to_string()),
        }
    }

    /// The number without its country in front, and the country it says. Only
    /// a code one of the two sides is of is taken for a country: a French
    /// number may begin with two letters that are another country's.
    fn apart<'a>(&'a self, other: &'a Self) -> (Option<&'a str>, &'a str) {
        let own = self.country.as_deref();
        if let Some((code, rest)) = self.number.split_at_checked(2)
            && !rest.is_empty()
        {
            let code = country_code(code);
            if [own, other.country.as_deref()]
                .iter()
                .any(|side| side.unwrap_or(UNSAID) == code)
            {
                return (Some(code), rest);
            }
        }
        (own, &self.number)
    }

    /// Whether the two are one number. A country's two letters in front make no
    /// difference; the same digits of two countries do, where both say theirs.
    pub(crate) fn is(&self, other: &Self) -> bool {
        let (ours, our_digits) = self.apart(other);
        let (theirs, their_digits) = other.apart(self);
        our_digits == their_digits
            && !our_digits.is_empty()
            && (ours.is_none() || theirs.is_none() || ours == theirs)
    }
}

/// A tax number of Greece begins with `EL`, and its country's code is `GR`.
fn country_code(code: &str) -> &str {
    if code == "EL" { "GR" } else { code }
}

/// A number as both sides are compared: capitals and digits, nothing between.
pub(crate) fn plain(number: &str) -> String {
    number
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}

/// The company this file is addressed to: the one with the tax number the file
/// gives for its buyer. Of several with it, the one the reader works in, where a
/// person reads the file; then the workspace's first, and else the lowest id. None when the file names no buyer by a
/// number, or no company of this workspace has the number.
///
/// The whole workspace writes its invoices with the invoice identity, so a
/// company with no number of its own has that one too, for its own reader.
pub(crate) async fn addressed(
    handle: &Handle,
    xml: &str,
    works_in: Option<&str>,
) -> Result<Option<String>> {
    let named = crate::check::buyer_numbers(xml);
    if named.is_empty() {
        return Ok(None);
    }
    let numbers = numbers(handle).await?;
    let has = |company: &str| {
        numbers
            .iter()
            .any(|(of, number)| of == company && named.iter().any(|named| named.is(number)))
    };
    if let Some(here) = works_in {
        let unnumbered = !numbers.iter().any(|(of, _)| of == here);
        if has(here) || (unnumbered && has_identity(handle, &named).await?) {
            return Ok(Some(here.to_string()));
        }
    }
    let mut found: Option<String> = None;
    for (company, number) in numbers {
        let first = company == DEFAULT_COMPANY;
        if named.iter().any(|named| named.is(&number))
            && (first || found.as_ref().is_none_or(|lowest| company < *lowest))
        {
            found = Some(company);
            if first {
                break;
            }
        }
    }
    Ok(found)
}

/// The tax numbers of this workspace's companies: the one on each company's own
/// partner, the one the company itself keeps, and for the first company the one
/// in the invoice identity, which the whole workspace writes its invoices with.
/// A module whose tables are not there answers none.
async fn numbers(handle: &Handle) -> Result<Vec<(String, TaxNumber)>> {
    let mut numbers = Vec::new();
    for company in xlarge_platform::identity::every_company(handle).await? {
        let partner = match &company.partner {
            Some(partner) => {
                xlarge_module_partners::published::tax_number_of(handle, partner).await?
            }
            None => None,
        };
        let country = partner.as_ref().and_then(|partner| partner.country.clone());
        let kept = partner.map(|partner| partner.tax_number);
        for number in [kept, company.tax_number].into_iter().flatten() {
            numbers.push((
                company.id.clone(),
                TaxNumber::new(&number, country.as_deref()),
            ));
        }
    }
    if let Some(number) = identity_number(handle).await? {
        numbers.push((DEFAULT_COMPANY.to_string(), number));
    }
    Ok(numbers)
}

/// The number in the invoice identity. It takes a Turkish number and no other.
async fn identity_number(handle: &Handle) -> Result<Option<TaxNumber>> {
    if xlarge_platform::schema::definitions_version(handle, "invoice")
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let seller = xlarge_module_invoice::published::seller(handle).await?;
    Ok(seller
        .tax_number
        .map(|number| TaxNumber::new(&number, Some("TR"))))
}

async fn has_identity(handle: &Handle, named: &[TaxNumber]) -> Result<bool> {
    let identity = identity_number(handle).await?;
    Ok(identity.is_some_and(|number| named.iter().any(|named| named.is(&number))))
}

/// The company the person who reads a file works in, for [`addressed`].
pub(crate) fn reader_works_in(handle: &Handle) -> Option<String> {
    write_company(handle, None).ok()
}

/// Give each draft and each Peppol document from before schema version 9 its
/// company: a draft its supplier invoice's or its purchase order's, a sent
/// document its invoice's, a received one its draft's, and the workspace's
/// first where the row does not say. Each table is written by one statement.
pub(crate) async fn give_old_documents_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE purchase_invoice
                 FROM edocument_draft WHERE company = NONE AND purchase_invoice != NONE;
             SELECT VALUE order_id
                 FROM edocument_draft WHERE company = NONE AND order_id != NONE;
             SELECT VALUE invoice
                 FROM account_peppol WHERE company = NONE AND invoice != NONE;",
        )
        .await
        .map_err(AppError::from)?;
    let mut given = BTreeMap::new();
    for (at, kind) in ["purchase_invoice", "purchase_order", "invoice"]
        .into_iter()
        .enumerate()
    {
        let ids: Vec<String> = response.take(at).map_err(AppError::from)?;
        for (id, company) in of_records(handle, kind, ids).await? {
            given.insert([kind, ":", &id].concat(), company);
        }
    }
    handle
        .guarded(
            "UPDATE edocument_draft SET
                 company = type::record('company',
                     $given[string::concat('purchase_invoice:', purchase_invoice ?? '')]
                     ?? $given[string::concat('purchase_order:', order_id ?? '')] ?? 'the'),
                 version = version + 1
             WHERE company = NONE;
             UPDATE account_peppol SET
                 company = IF draft != NONE THEN
                         type::record('edocument_draft', draft).company
                             ?? type::record('company', 'the')
                     ELSE type::record('company',
                         $given[string::concat('invoice:', invoice ?? '')] ?? 'the') END,
                 version = version + 1
             WHERE company = NONE;",
        )
        .bind("given", serde_json::json!(given))
        .run()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::TaxNumber;

    /// Two numbers and the country each side says, and whether they are one.
    #[test]
    fn two_numbers_are_one_whatever_country_stands_in_front() {
        for (one, its, other, theirs, same) in [
            ("2222222228", "", "2222222228", "", true),
            ("TR2222222228", "", "2222222228", "", true),
            ("TR2222222228", "TR", "2222222228", "TR", true),
            ("tr 222.222-2228", "", "2222222228", "TR", true),
            ("TR2222222228", "TR", "TR2222222228", "", true),
            ("DE123456789", "", "123456789", "DE", true),
            ("DE123456789", "DE", "DE123456789", "DE", true),
            ("DE 123 456 789", "DE", "123456789", "", true),
            ("123456789", "de", "DE123456789", "DE", true),
            // Greece writes its number with `EL`.
            ("EL123456789", "GR", "123456789", "GR", true),
            ("EL123456789", "", "123456789", "GR", true),
            // A French number may begin with letters that are a country's.
            ("DE123456789", "FR", "FRDE123456789", "FR", true),
            // Another number.
            ("2222222228", "TR", "1111111114", "TR", false),
            ("2222222228", "TR", "222222222", "TR", false),
            // The same digits of two countries, both said.
            ("DE123456789", "DE", "123456789", "PT", false),
            ("DE123456789", "DE", "PT123456789", "PT", false),
            ("123456789", "DE", "123456789", "PT", false),
            // One side says no country.
            ("123456789", "", "123456789", "PT", true),
            // Letters that are neither side's country are the number's own.
            ("AB123456789", "TR", "123456789", "TR", false),
            // Nothing is nobody's number.
            ("", "", "", "", false),
            ("TR", "TR", "", "TR", false),
            ("-", "", ".", "", false),
        ] {
            let left = TaxNumber::new(one, Some(its));
            let right = TaxNumber::new(other, Some(theirs));
            assert_eq!(
                left.is(&right),
                same,
                "{one} ({its}) and {other} ({theirs})"
            );
            assert_eq!(
                right.is(&left),
                same,
                "{other} ({theirs}) and {one} ({its})"
            );
        }
    }
}
