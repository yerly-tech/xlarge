use xlarge_platform::registry::ActionDef;

use super::{fiscal, invoicing, parties, settlement, terms};

pub fn definitions() -> Vec<ActionDef> {
    let mut actions = Vec::new();
    actions.extend(invoicing::definitions());
    actions.extend(parties::definitions());
    actions.extend(settlement::definitions());
    actions.extend(fiscal::definitions());
    actions.extend(terms::definitions());
    actions.extend(crate::margins::definitions());
    actions.extend(crate::letters::definitions());
    actions
}
