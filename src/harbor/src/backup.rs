//! Backups, restores and the night's schedule (spec 147, task 4).
//!
//! A backup is the takeout the server already offers (`xlarge-server admin tenant
//! export`, the one `deploy/server/backup.sh` writes every night) plus the data
//! folder, in one folder named by the moment it was taken, and the newest N are
//! kept. A restore takes a backup of the stack as it is first, and only then
//! puts the older one back. The schedule is a systemd timer where systemd runs
//! the machine, and a cron line printed where it does not.
//!
//! The folder a backup is written to is one of the wizard's answers, so the
//! command line, the terminal UI and the MCP server all pass the same one.

mod model;
mod restore;
mod schedule;
mod take;
#[cfg(test)]
mod tests;
mod verify;

pub use model::Backup;
pub use model::BackupPlan;
pub use model::BackupRequest;
pub use model::Backups;
pub use model::CHECKSUM_FILE;
pub use model::CRON_TIME;
pub use model::DATA_DIR;
pub use model::EXPORT_IN_CONTAINER;
pub use model::KEEP;
pub use model::ON_CALENDAR;
pub use model::RESTORE_IN_CONTAINER;
pub use model::TENANT;
pub use model::TIMER;
pub use model::UNIT_DIR;
pub use model::is_name;
pub(crate) use model::is_own;
pub use model::moment;
pub(crate) use model::moment_text;
pub(crate) use model::{ROLLBACK_CHECK, ROLLBACK_CHECK_FILES};
pub use restore::RestorePlan;
pub use restore::Restored;
pub(crate) use restore::Stack;
pub use restore::put_back;
pub(crate) use restore::put_back_on;
pub use restore::restore;
pub(crate) use restore::restore_stack;
pub(crate) use restore::verify_live;
pub use schedule::ScheduleKind;
pub use schedule::SchedulePlan;
pub use schedule::Scheduled;
pub use schedule::schedule;
pub use take::backup;
pub(crate) use take::compose_backup;
pub(crate) use take::folder_of;
pub use take::list;
pub(crate) use take::own_names;
pub(crate) use take::publish;
pub(crate) use take::remove;
pub(crate) use take::start;
pub(crate) use verify::installed_version;
pub(crate) use verify::seal;
pub use verify::verify;
