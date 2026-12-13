//! Wires the currency list into the places the platform asks for (ADR 0050).
//!
//! The call lives in this file so `modules.rs` still names each module once.

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_platform::money::wire_places(|code| {
        xlarge_module_currency::iso::find(code).map(|currency| currency.places)
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_the_currency_list_into_the_platform() {
        super::wire();
        for (code, places) in [("JPY", 0), ("KWD", 3), ("TRY", 2), ("try", 2), ("???", 2)] {
            assert_eq!(xlarge_platform::money::places_of(code), places, "{code}");
        }
    }
}
