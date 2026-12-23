//! Wires purchase's receipts into the purchases port invoice owns (ADR 0050).
//!
//! The call lives in this file so `modules.rs` still names each module once.

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_accounting::posting::wire_receipts();
    xlarge_module_invoice::purchases::wire(&xlarge_module_purchase::bought::RECEIPTS);
    xlarge_module_invoice::intercompany::wire(&xlarge_module_purchase::intercompany::BILLS);
    xlarge_module_accounting::autopost::wire(&xlarge_module_purchase::bill_hold::HELD);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_purchase_into_invoice() {
        super::wire();
        assert!(xlarge_module_invoice::purchases::is_wired());
        assert!(xlarge_module_invoice::intercompany::is_wired());
        assert!(xlarge_module_accounting::autopost::is_wired());
    }
}
