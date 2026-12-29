//! The platform's own actions: who is here, what they are told, and what runs
//! by itself.
//!
//! They are declared exactly like a module's actions and travel the same way,
//! so inviting a colleague is audited, permission-checked and callable by an
//! agent without a single line of special handling. Their permission names
//! begin with the part of the platform they belong to, which is what marks them
//! as being about the workspace rather than about the work: an operator may see
//! who is here and may not change it.

mod account;
mod attachments;
mod companies;
mod grants;
mod notices;
mod people;
mod scheduled;
mod series_notes;
mod shared;

#[cfg(test)]
mod tests;

use crate::registry::ActionDef;

#[cfg(test)]
use crate::identity::Role;
#[cfg(test)]
use crate::registry::ActionKind;

pub use companies::COMPANIES;
pub use grants::{SUBJECTS, delegate, give, recall, take};
pub use people::{
    ACCOUNT_CLOSED, MODULE_ACCESS, ROLE_CHANGE, may_disable, may_mail_an_invitation,
    sensitive_effects,
};
pub(crate) use shared::guard_way_in;

pub fn definitions() -> Vec<ActionDef> {
    let mut defined = Vec::new();
    defined.extend(people::seats_and_invitations());
    defined.extend(notices::notifications());
    defined.extend(notices::alerts());
    defined.extend(scheduled::definitions());
    defined.extend(attachments::definitions());
    defined.extend(people::set_password());
    defined.extend(account::passkeys());
    defined.extend(account::sessions_digest_language());
    defined.extend(series_notes::series());
    defined.extend(series_notes::notes());
    defined.extend(account::sessions_and_second_step());
    defined.extend(people::person_and_second_step());
    defined.extend(people::modules_and_accounts());
    defined.extend(crate::password::definitions());
    defined
}
