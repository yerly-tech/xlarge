//! Every `xlarge-server admin` command (spec 087): workspaces made, listed, exported, imported and deleted; people; schemas; the chain; entitlements; the demo; and what they share: provisioning, restoring, the machine's note in a workspace's chain.

use super::*;

mod auditing;
mod backups;
mod commands;
mod provisioning;
mod schema;
mod tenants;
#[cfg(test)]
mod tests;
mod users;

pub(crate) use auditing::{
    as_the_machine, audit_command, note_in_the_chain, note_in_the_chain_by_the_machine,
};
#[cfg(test)]
pub(crate) use backups::restore;
pub use backups::restore_onto;
pub(crate) use backups::{a_newest_takeout, check_restore, newest_takeout};
pub(crate) use commands::{
    DemoCommand, EntitlementCommand, JobsCommand, WordsCommand, words_command,
};
pub(crate) use provisioning::{
    bring_up_to_date, dependencies_are_granted, load_country_package_after_grant,
    mark_existing_and_load, nothing_granted_needs, provision_as,
};
#[cfg(test)]
pub(crate) use provisioning::{
    defined_by_this_build, grant_community, provision, remove_what_this_build_does_not_define,
};
pub use provisioning::{provision_trial, provision_with_plan};
pub(crate) use schema::{SchemaAction, schema_command};
#[cfg(test)]
pub(crate) use tenants::parse_state;
pub(crate) use tenants::{TenantCommand, tenant_command, tenant_handle};
pub(crate) use users::{UserCommand, seed_developer, user_command};
