//! This module's earlier key, and moving what a workspace and the platform
//! kept under it (`xlarge_platform::module_rename`).

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::module_rename::{self, Rename};

/// A report row's refusal code is one of this module's codes, and is read
/// through the dictionaries: it moves with the key.
const CODES: &[(&str, &str)] = &[("report", "code")];

fn rename(now: &str) -> Rename<'_> {
    Rename {
        earlier: crate::EARLIER_KEY,
        now,
        codes: CODES,
    }
}

/// A workspace's tables, grants, jobs and marks.
pub async fn move_workspace(handle: &Handle) -> Result<bool> {
    let manifest = crate::manifest()?;
    module_rename::move_workspace(handle, &rename(&manifest.key)).await
}

/// One workspace's rows in the platform's database.
pub async fn move_platform(platform: &Handle, tenant: &str) -> Result<()> {
    let manifest = crate::manifest()?;
    module_rename::move_platform(platform, tenant, &rename(&manifest.key)).await
}
