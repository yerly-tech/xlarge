//! What this module answers when it is asked by name
//! (`xlarge_platform::lookup`), for the parts of the product that name no
//! module's crate.

use std::collections::BTreeMap;

use xlarge_platform::lookup;

/// How many places each currency's amounts are written to, by code. A code
/// that is not here has two.
pub const PLACES: &str = "currency.places";

fn places() -> BTreeMap<&'static str, u32> {
    crate::iso::all()
        .iter()
        .filter(|currency| currency.places != 2)
        .map(|currency| (currency.code, currency.places))
        .collect()
}

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    lookup::answer(PLACES, |_handle, _question| {
        Box::pin(async { lookup::reply(places()) })
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_answer_names_every_currency_that_has_not_two_places() {
        let places = super::places();
        assert_eq!(places.get("JPY"), Some(&0));
        assert_eq!(places.get("KWD"), Some(&3));
        assert_eq!(places.get("TRY"), None);
        for currency in crate::iso::all() {
            assert_eq!(
                places.get(currency.code).copied().unwrap_or(2),
                currency.places,
                "{}",
                currency.code
            );
        }
    }
}
