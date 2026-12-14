//! An activity on a record, and a person's own to-do (spec 178).
//!
//! The five common types are seeded when a workspace is migrated. Planned,
//! today and overdue are read from the due day against the workspace's today,
//! so a row does not have to be rewritten overnight to change its group.

mod definitions;
mod lifecycle;
mod mine;
mod plans;
mod records;
mod shared;
mod types;

pub use definitions::{SUBJECTS, definitions};
pub use lifecycle::{done, get, reschedule, schedule};
pub use mine::{AddMine, add_mine, mine, one, open_count};
pub use plans::{
    AddLine, AddPlan, Launch, Launched, Plan, PlanLine, PlanRow, add_line, add_plan, launch, plan,
    plans,
};
pub use records::{keep, of};
pub use types::{
    Activity, ActivityType, Cancel, Done, Keep, Reschedule, Schedule, ensure_types, types,
};

pub(crate) use records::{found, missing_table};

use crate::context::Ctx;
use crate::error::{AppError, Result};
use serde::Serialize;

use lifecycle::open_for;

/// Remove an activity that is still open. A finished one stays.
pub async fn cancel(ctx: &Ctx, input: Cancel) -> Result<Activity> {
    let current = open_for(ctx, &input.id, input.version).await?;
    // The version sits in the delete. A reschedule that lands after the read
    // above moves the version, and this then matches nothing.
    ctx.handle()
        .conn()
        .query(
            "LET $gone = (DELETE type::record('activity', $id)
                 WHERE done = false AND version = $version
                 RETURN BEFORE);
             IF array::len($gone) = 0 { THROW '{\"code\":\"activities.stale\",\"field\":\"version\"}' };",
        )
        .bind(("id", input.id))
        .bind(("version", input.version))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(current)
}

/// Open activities for the person asking, split by the day they are due.
/// A finished one is not in any group. The answer has no `rows` key: the
/// screen binds each group on its own.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Groups {
    pub overdue: Vec<Activity>,
    pub today: Vec<Activity>,
    pub planned: Vec<Activity>,
}
