//! Wires bank's accounts into the invoice ports (ADR 0050): the one euro
//! account for the EPC code, and the company's account an e-invoice names
//! for payment, copied onto the invoice when it is issued. Beside them, the
//! country package's names for the exemption codes an invoice's file prints.
//!
//! The call lives in this file so `modules.rs` still names each module once.

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_invoice::epc::wire(&xlarge_module_bank::euro::ONE_EURO);
    xlarge_module_invoice::payee::wire(&xlarge_module_bank::payee::COMPANY_ACCOUNT);
    xlarge_module_invoice::exemption::wire(&xlarge_module_country::gib::NAMES);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_the_euro_account_into_the_invoice() {
        super::wire();
        assert!(xlarge_module_invoice::epc::is_wired());
        assert!(xlarge_module_invoice::payee::is_wired());
        assert!(xlarge_module_invoice::exemption::is_wired());
    }
}
