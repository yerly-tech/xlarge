use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::backup;
use crate::docker::Docker;
use crate::system::System;

use super::plan::{HealthCheck, UpdatePlan, Updated};
use super::{Journal, find_record, roll_back, run};

/// How many updates `xlarge rollback` will still put back (ADR 0049).
pub const ROLLBACK_KEEP: usize = 5;

/// Take the release a plan describes.
///
/// An open journal is finished or rolled back first. The new release is not
/// started on top of one that was killed (ADR 0049).
pub fn update(
    plan: &UpdatePlan,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Updated, Error> {
    if let Some(done) = resume(&plan.request.install_dir, docker, system, check)? {
        return Ok(done);
    }
    let mut journal = Journal::begin(plan);
    #[cfg(target_os = "linux")]
    if journal.moves_store {
        // Do this before maintenance, including for projects predating
        // group_add. The old file remains available for rollback.
        for compose in [&mut journal.compose_before, &mut journal.compose_after] {
            *compose = crate::install::grant_container_reads(
                &journal.install_dir, std::mem::take(compose),
            ).map_err(|e| Error::Plan(format!(
                "check the namespace, password and Caddyfile mounts before moving the store: {e}"
            )))?;
        }
    }
    journal.save()?;
    run(&mut journal, docker, system, check)
}

/// Finish or roll back an open journal. `None` when there is nothing open.
/// The next `xlarge` run calls this before the command it was asked for.
pub fn resume(
    install_dir: &Path,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Option<Updated>, Error> {
    let Some(mut journal) = Journal::load(install_dir)? else {
        return Ok(None);
    };
    if !journal.open {
        return Ok(None);
    }
    Ok(Some(run(&mut journal, docker, system, check)?))
}

/// What a hand rollback will do. Nothing is changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollbackPlan {
    /// The backup that would be restored.
    pub backup: String,
    /// The version that backup was taken from.
    pub from_version: String,
    /// The version the update moved to.
    pub to_version: String,
    /// The steps, in order.
    pub steps: Vec<String>,
}

/// What `xlarge rollback` was asked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollbackRequest {
    /// The folder the stack lives in.
    pub install_dir: PathBuf,
    /// Where backups go, when the history does not already say.
    pub backup_dir: PathBuf,
    /// A backup from the last [`ROLLBACK_KEEP`] updates. The newest, when
    /// nothing is named.
    pub id: Option<String>,
}

/// The plan for putting one of the last [`ROLLBACK_KEEP`] updates back.
pub fn plan_rollback(install_dir: &Path, id: Option<&str>) -> Result<RollbackPlan, Error> {
    let record = find_record(install_dir, id)?;
    Ok(RollbackPlan {
        backup: record.backup.clone(),
        from_version: record.from_version.clone(),
        to_version: record.to_version.clone(),
        steps: vec![
            "turn maintenance on".to_string(),
            "stop the stack".to_string(),
            format!("restore {}", record.backup),
            format!("start {} again", record.from_version),
            "check every service and turn maintenance off".to_string(),
        ],
    })
}

/// Put one of the last [`ROLLBACK_KEEP`] updates back, by hand.
pub fn rollback(
    request: &RollbackRequest,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Updated, Error> {
    if let Some(done) = resume(&request.install_dir, docker, system, check)? {
        return Ok(done);
    }
    let record = find_record(&request.install_dir, request.id.as_deref())?;
    let mut journal = Journal::rollback_of(&request.install_dir, &record);
    // Before the release is stopped, not after.
    backup::verify(&journal.backup_folder)?;
    journal.save()?;
    roll_back(&mut journal, docker, system, check)
}
