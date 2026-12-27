//! Wires invoice's company-partner writer into the slot the platform owns
//! (spec 189, ADR 0050), and its answer to what a partner's card lacks before
//! automatic posting into the one partners owns.
//!
//! The call lives in this file so `modules.rs` still names each module once.

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_platform::company_partner::wire(&xlarge_module_invoice::company_partner::MAKER);
    xlarge_module_partners::autopost::wire(&xlarge_module_invoice::needs::ASKED);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_the_company_partner() {
        super::wire();
        assert!(xlarge_platform::company_partner::is_wired());
        assert!(xlarge_module_partners::autopost::is_wired());
    }
}
