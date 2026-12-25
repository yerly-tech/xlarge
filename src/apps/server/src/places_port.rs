//! Wires the currency list's answer into the lookups asked by name (ADR 0050).
//!
//! The door tells the browser how many places each currency has and names no
//! module's crate. The call lives in this file so `modules.rs` still names
//! each module once.

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_currency::lookups::wire();
}

#[cfg(test)]
mod tests {
    /// Numbers that are whole minor units of the workspace's own currency, or
    /// a decimal in it: 65 is 65 yen there. Their words name no one currency's
    /// coin. An amount that is hundredths in every currency is not here.
    const IN_THE_CURRENCY_S_OWN_UNIT: [&str; 23] = [
        "accounting.analytic_base",
        "accounting.field.base_kurus",
        "accounting.field.kurus",
        "company_events.bad_price",
        "company_events.field.price",
        "crm.amount_overflow",
        "crm.field.monthly_kurus",
        "crm.field.recurring_kurus",
        "crm.field.weighted_kurus",
        "crm.field.worth_kurus",
        "crm.metric.weighted_kurus",
        "crm.metric.worth_kurus",
        "payment.card_bad_amount",
        "payment.field.card_amount",
        "payment.terminal_bad_amount",
        "pos.field.tip",
        "sales.field.margin",
        "stock.field.landed_amount",
        "stock.field.landed_share",
        "stock.landed_cost_amount",
        "trainings.outside.price",
        "website.bad_price",
        "website.delivery.bad_rule",
    ];

    #[test]
    fn an_amount_in_the_currency_s_own_unit_is_not_labelled_in_kurus() {
        for language in ["en", "tr", "de"] {
            let words = crate::modules::dictionary(language).expect("a dictionary");
            for code in IN_THE_CURRENCY_S_OWN_UNIT {
                let said = words[code].as_str().unwrap_or_else(|| panic!("{code}"));
                // turkish-on-purpose: the lira's coin is the word looked for.
                let named = said.to_lowercase().contains("kuruş");
                assert!(!named, "{language} {code}: {said}");
            }
        }
    }
}
