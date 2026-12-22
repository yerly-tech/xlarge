//! A workspace mailbox read over IMAP (spec 178).
//!
//! The owner enters where the mailbox is and its password. The password is
//! sealed under the server's key, as the outgoing server's is, and is never
//! shown again. Gmail and Outlook sign in with XOAUTH2 instead, using the
//! workspace grant, renewed before it expires. Each night the mailbox is
//! read. A message to an alias lands on the record that alias names: a reply
//! on a channel, or, through a port the host wires once (ADR 0050), a new
//! lead, a new ticket, or an applicant for the job opening the alias names.
//! A message already read is not landed twice, and neither is one that two
//! reads claim at the same moment: the memory row is written before the
//! lander runs. Attachments are kept with the record. A letter stays waiting
//! until its record and its files are written: a read stopped mid-way, or a
//! file the store refused, leaves it for a later read, which writes the
//! record under the same id and so never opens a second one.

mod definitions;
mod fence;
mod imap;
mod landing;
mod letter;
mod port;
mod settings;
mod state;

pub use definitions::definitions;
pub use imap::{ReadLimits, fetch, fetch_within};
pub use landing::sender_proved;
pub(crate) use landing::{may_land, table_of};
pub use port::refusal_words_with;
pub use port::{Arrived, IncomingFile, OpeningMail};
pub use port::{land_leads_with, land_openings_with, land_tickets_with};
pub use port::{leads_are_wired, openings_are_wired, tickets_are_wired};
pub use port::{open_lead, open_opening, open_ticket};
pub use settings::{Alias, AliasSetting, BoxSetting};
pub use settings::{aliases, allow_inside, remove_alias};
pub use settings::{set, set_alias, shown};
pub(crate) use state::{Claim, Claimed, claim, finish, release, remember, stamp, written_before};
